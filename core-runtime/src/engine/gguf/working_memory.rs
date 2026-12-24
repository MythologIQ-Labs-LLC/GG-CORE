//! Per-request working memory for a GGUF context, derived from model metadata.
//!
//! A request creates one llama.cpp context: a KV cache sized by `n_ctx` (f16
//! by default, optionally `q8_0`, see [`KvCacheKind`]) plus compute buffers
//! sized by `n_ubatch`. [`ContextShape`] is the single
//! source of the context parameters *and* the estimate, so they cannot drift.
//! The estimate is admitted against the shared total before llama.cpp runs,
//! which keeps allocation failures (and llama.cpp's retention on its
//! compute-buffer failure path) from being reached at the Job Object cap.
//!
//! Fail-closed: the compute term always includes the non-flash-attention
//! score + softmax bound, whatever [`FlashAttentionPolicy`] the context uses
//! (`Auto` may fall back to the non-flash path, so the estimate never assumes
//! the smaller flash working set); zero, missing, malformed or unsupported metadata
//! (see [`ModelDims::bounded`]) and arithmetic overflow yield `usize::MAX`,
//! which admission refuses before any native allocation.

pub use super::working_memory_kv::KvCacheKind;
use super::FlashAttentionPolicy;

/// Fixed micro-batch the context is created with (llama.cpp's default).
pub const N_UBATCH: u32 = 512;

const F32: u64 = 4;
const MARGIN_NUM: u64 = 9; // x1.125
const MARGIN_DEN: u64 = 8;
const OVERHEAD: u64 = 32 * 1024 * 1024; // output buffer, graph metadata, threads

/// Context parameters every request uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextShape {
    pub n_ctx: u32,
    pub n_ubatch: u32,
    /// llama.cpp flash-attention policy (`GgufConfig::flash_attn`).
    pub flash_attn: FlashAttentionPolicy,
    /// Whether this load requested GPU layers. When false, the KV cache and
    /// ops also stay on the CPU, so `n_gpu_layers = 0` means CPU-only even in
    /// a CUDA/Metal build (llama.cpp otherwise offloads both by default).
    pub gpu_offload: bool,
    /// K and V cache element type (`GgufConfig::kv_type`, default f16).
    pub kv_type: KvCacheKind,
    /// Per-slot prefix KV reuse policy (`GgufConfig::prefix_cache`). Not an
    /// allocation parameter: the estimate ignores it.
    pub prefix_cache: bool,
}

impl ContextShape {
    pub fn new(n_ctx: u32) -> Self {
        Self {
            n_ctx,
            n_ubatch: N_UBATCH,
            flash_attn: FlashAttentionPolicy::Auto,
            gpu_offload: false,
            kv_type: KvCacheKind::F16,
            prefix_cache: false,
        }
    }
}

/// Model dimensions read from GGUF metadata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModelDims {
    pub n_layer: u64,
    pub n_embd: u64,
    pub n_head: u64,
    pub n_head_kv: u64,
    pub n_vocab: u64,
    pub n_ff: Option<u64>,
    pub head_k: Option<u64>,
    pub head_v: Option<u64>,
    /// A shape the formula cannot bound: recurrent/hybrid state, mixture of
    /// experts, per-layer (array) head or FFN metadata, or unparsable values.
    pub unsupported: bool,
}

impl ModelDims {
    /// The dims the formula may use, or `None` when no safe bound exists.
    ///
    /// Fail-closed rules: every core dimension must be nonzero; the FFN
    /// width must be present and nonzero (no guessed multiple of `n_embd`);
    /// explicit head lengths must be nonzero, and derived ones must divide
    /// evenly; an out-of-range KV head count is replaced by `n_head` (the
    /// upper bound, since KV heads never exceed query heads).
    pub fn bounded(&self) -> Option<Self> {
        let core = [self.n_layer, self.n_embd, self.n_head, self.n_vocab];
        if self.unsupported || core.contains(&0) || !matches!(self.n_ff, Some(f) if f > 0) {
            return None;
        }
        let derived = self
            .n_embd
            .is_multiple_of(self.n_head)
            .then(|| self.n_embd / self.n_head);
        let head = |explicit: Option<u64>| match explicit {
            Some(0) => None,
            Some(h) => Some(h),
            None => derived,
        };
        let kv_ok = (1..=self.n_head).contains(&self.n_head_kv);
        Some(Self {
            head_k: Some(head(self.head_k)?),
            head_v: Some(head(self.head_v)?),
            n_head_kv: if kv_ok { self.n_head_kv } else { self.n_head },
            ..*self
        })
    }
}

/// Bytes one request's context can commit (estimate >= real need), or
/// `usize::MAX` (never admissible) when the shape cannot be bounded.
pub fn working_memory_estimate(dims: &ModelDims, shape: &ContextShape) -> usize {
    dims.bounded()
        .and_then(|d| raw_bytes(&d, shape))
        .and_then(|b| b.checked_mul(MARGIN_NUM))
        .map(|b| b.div_ceil(MARGIN_DEN))
        .and_then(|b| b.checked_add(OVERHEAD))
        .and_then(|b| usize::try_from(b).ok())
        .unwrap_or(usize::MAX)
}

fn raw_bytes(d: &ModelDims, s: &ContextShape) -> Option<u64> {
    if s.n_ctx == 0 || s.n_ubatch == 0 {
        return None;
    }
    let (ctx, ub) = (u64::from(s.n_ctx), u64::from(s.n_ubatch));
    let (head_k, head_v) = (d.head_k?, d.head_v?);
    let cells = d.n_layer.checked_mul(ctx)?.checked_mul(d.n_head_kv)?;
    let k = s.kv_type.cache_bytes(cells.checked_mul(head_k)?, head_k)?;
    let v = s.kv_type.cache_bytes(cells.checked_mul(head_v)?, head_v)?;
    let kv = k.checked_add(v)?;
    let rows = d
        .n_vocab
        .checked_add(d.n_ff?)?
        .checked_add(d.n_embd.checked_mul(2)?)?;
    let activations = ub.checked_mul(rows)?.checked_mul(F32)?;
    // Non-flash attention: scores and their softmax may both be live.
    let scores = ub
        .checked_mul(ctx)?
        .checked_mul(d.n_head)?
        .checked_mul(F32 * 2)?;
    kv.checked_add(activations)?.checked_add(scores)
}

#[cfg(feature = "gguf")]
mod native {
    use std::num::NonZeroU32;

    use llama_cpp_2::context::params::LlamaContextParams;
    use llama_cpp_2::model::LlamaModel;

    use super::{ContextShape, ModelDims};
    use crate::engine::gguf::GgufConfig;

    impl ContextShape {
        /// llama.cpp context parameters for this shape, with the flash
        /// policy always explicit (`FlashAttentionPolicy::as_llama`).
        pub fn params(&self, n_threads: i32) -> LlamaContextParams {
            LlamaContextParams::default()
                .with_n_ctx(NonZeroU32::new(self.n_ctx))
                .with_n_ubatch(self.n_ubatch)
                .with_type_k(self.kv_type.as_llama())
                .with_type_v(self.kv_type.as_llama())
                .with_n_threads(n_threads)
                .with_n_threads_batch(n_threads)
                .with_offload_kqv(self.gpu_offload)
                .with_op_offload(self.gpu_offload)
                .with_flash_attention_policy(self.flash_attn.as_llama())
        }
    }

    /// The context shape for `n_ctx` and this model's per-request estimate.
    pub fn shape_for(model: &LlamaModel, n_ctx: u32) -> (ContextShape, usize) {
        let shape = ContextShape::new(n_ctx);
        (
            shape,
            super::working_memory_estimate(&model_dims(model), &shape),
        )
    }

    /// The full context shape a load config selects and its estimate, so the
    /// KV type is part of the estimate (`shape_for` alone assumes f16).
    pub fn shape_for_config(model: &LlamaModel, config: &GgufConfig) -> (ContextShape, usize) {
        let shape = ContextShape {
            flash_attn: config.flash_attn,
            gpu_offload: config.n_gpu_layers > 0,
            kv_type: config.kv_type,
            prefix_cache: config.prefix_cache,
            ..ContextShape::new(config.n_ctx)
        };
        (
            shape,
            super::working_memory_estimate(&model_dims(model), &shape),
        )
    }

    /// Read the dimensions the estimate needs from a loaded model.
    pub fn model_dims(model: &LlamaModel) -> ModelDims {
        let arch = model.meta_val_str("general.architecture").ok();
        let raw = |key: &str| -> Option<String> {
            let arch = arch.as_deref()?;
            model.meta_val_str(&format!("{arch}.{key}")).ok()
        };
        // Present but not a scalar integer (per-layer array, garbage).
        let malformed = |key: &str| raw(key).is_some_and(|v| v.trim().parse::<u64>().is_err());
        let scalar = |key: &str| raw(key).and_then(|v| v.trim().parse::<u64>().ok());
        let per_layer = [
            "attention.head_count",
            "attention.head_count_kv",
            "feed_forward_length",
        ];
        let experts = scalar("expert_count").unwrap_or(0) > 0 || malformed("expert_count");
        ModelDims {
            n_layer: u64::from(model.n_layer()),
            n_embd: u64::try_from(model.n_embd()).unwrap_or(0),
            n_head: u64::from(model.n_head()),
            n_head_kv: u64::from(model.n_head_kv()),
            n_vocab: u64::try_from(model.n_vocab()).unwrap_or(0),
            n_ff: scalar("feed_forward_length"),
            head_k: scalar("attention.key_length"),
            head_v: scalar("attention.value_length"),
            unsupported: model.is_recurrent()
                || model.is_hybrid()
                || experts
                || per_layer.iter().any(|k| malformed(k))
                || malformed("attention.key_length")
                || malformed("attention.value_length"),
        }
    }
}

#[cfg(feature = "gguf")]
pub use native::{model_dims, shape_for, shape_for_config};

#[cfg(test)]
#[path = "working_memory_tests.rs"]
mod tests;
