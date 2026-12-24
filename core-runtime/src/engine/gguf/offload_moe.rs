//! Context shape and working-memory estimate for a load, including the
//! opt-in mixture-of-experts bound.
//!
//! `working_memory::model_dims` marks every MoE model unsupported, so its
//! estimate is `usize::MAX` and admission refuses it. This module supplies a
//! conservative, *unqualified* MoE compute bound (`bounds_for`): with
//! `MoeExpertPlacement::Cpu` for scalar-metadata MoE models, and with any
//! placement under gguf-cuda GPU offload for the hybrid allowlist, whose
//! bound was derived per architecture. It counts every expert activation
//! wherever the weights are. Everything else still refuses. The FFN rows of
//! the dense formula are replaced by the dense FFN width plus
//! `3 * n_expert_used * n_ff_exp` (gate, up and their product per selected
//! expert) `+ n_expert_used * n_embd` (expert outputs) `+ n_expert` (router
//! logits) `+ 3 * n_shared * n_ff_shexp` (shared experts). An indexer cache
//! or routed value experts are not in that formula and refuse. KV and score
//! terms are unchanged. Recurrent/hybrid models (outside the hybrid
//! allowlist), per-layer arrays (read from the file, since llama.cpp's
//! metadata strings omit arrays) and any malformed or missing expert
//! metadata still refuse. A dense estimate is refused too when any dense
//! dimension is a per-layer array in the file.

use std::collections::HashMap;
use std::path::Path;

use llama_cpp_2::model::LlamaModel;

use super::super::offload_projection::gguf_dir::read_arrays;
use super::super::working_memory::{
    model_dims, shape_for_config, working_memory_estimate, ContextShape, ModelDims,
};
use super::super::working_memory_hybrid::{
    hybrid_dims, hybrid_estimate, HYBRID_ARCHES, HYBRID_ARRAY_KEYS,
};
use super::super::{GgufConfig, MoeExpertPlacement};

#[path = "offload_moe_shape.rs"]
mod shape;
use shape::{moe_shape, MoeShape};

const DENSE_KEYS: [&str; 5] = [
    "attention.head_count",
    "attention.head_count_kv",
    "feed_forward_length",
    "attention.key_length",
    "attention.value_length",
];
const MOE_KEYS: [&str; 5] = [
    "expert_count",
    "expert_used_count",
    "expert_feed_forward_length",
    "expert_shared_feed_forward_length",
    "expert_shared_count",
];

/// Keys (any value) naming allocations the generic MoE bound does not model:
/// a second indexer cache and routed value experts.
const UNMODELLED_KEYS: [&str; 5] = [
    "attention.indexer.head_count",
    "attention.indexer.key_length",
    "attention.indexer.top_k",
    "attention.value_expert_count",
    "attention.value_expert_used_count",
];

/// Which MoE bounds a load may use: `(generic, hybrid allowlist)`.
fn bounds_for(placement: MoeExpertPlacement, gpu_offload: bool, cuda: bool) -> (bool, bool) {
    match placement {
        MoeExpertPlacement::Cpu => (true, true),
        MoeExpertPlacement::Gpu | MoeExpertPlacement::CpuBlocks(_) => (false, gpu_offload && cuda),
    }
}

/// The context shape for this load and its per-request estimate.
pub(super) fn context_for(
    model: &LlamaModel,
    path: &Path,
    config: &GgufConfig,
) -> (ContextShape, usize) {
    // One shape for params and estimate: n_ctx, GPU offload, flash policy
    // (the estimate keeps the non-flash score bound whatever the policy),
    // KV cache type and the prefix-reuse policy.
    let (shape, bytes) = shape_for_config(model, config);
    if bytes != usize::MAX && !dense_scalars_in_file(model, path) {
        return (shape, usize::MAX);
    }
    if bytes != usize::MAX {
        return (shape, bytes);
    }
    let cuda = cfg!(feature = "gguf-cuda");
    let (generic, hybrid) = bounds_for(config.moe_experts, shape.gpu_offload, cuda);
    let bytes = generic
        .then(|| moe_estimate(model, path, &shape))
        .flatten()
        .or_else(|| {
            hybrid
                .then(|| hybrid_moe_estimate(model, path, &shape))
                .flatten()
        });
    (shape, bytes.unwrap_or(usize::MAX))
}

/// The hybrid attention + recurrent + QSA bound for an allowlisted
/// architecture (`working_memory_hybrid.rs`), with the same MoE rows.
/// Array metadata comes from the file itself (`offload_gguf_arrays.rs`):
/// llama.cpp's string map holds no arrays. Any read failure refuses.
fn hybrid_moe_estimate(model: &LlamaModel, path: &Path, shape: &ContextShape) -> Option<usize> {
    let arch = model.meta_val_str("general.architecture").ok()?;
    if !HYBRID_ARCHES.contains(&arch.as_str()) || !model.is_hybrid() {
        return None;
    }
    let arrays = scalar_only(path, &arch, &MOE_KEYS, &HYBRID_ARRAY_KEYS)?;
    let meta = Meta { model, arch };
    // Per-layer expert arrays would fall back to a smaller dense width.
    if MOE_KEYS.iter().any(|k| meta.malformed(k)) {
        return None;
    }
    let n_vocab = u64::try_from(model.n_vocab()).ok()?;
    let raw = |key: &str| {
        let full = format!("{}.{key}", meta.arch);
        meta.raw(key).or_else(|| arrays.get(&full).cloned())
    };
    let dims = hybrid_dims(&raw, n_vocab)?;
    // `qwen4exp` always builds one shared expert and falls back to the dense
    // width when its own is missing: an unstated width is not zero rows.
    let moe = moe_shape(|key| meta.scalar(key)).filter(MoeShape::has_shared)?;
    let bytes = hybrid_estimate(&dims, moe.rows(dims.n_embd)?, shape);
    (bytes != usize::MAX).then_some(bytes)
}

/// The `wanted` arrays of the file at `path`, or `None` when the file cannot
/// be read or any `scalars` key is an array. llama.cpp's string map holds no
/// arrays, so `Meta::malformed` alone cannot see a per-layer array.
fn scalar_only(
    path: &Path,
    arch: &str,
    scalars: &[&str],
    wanted: &[&str],
) -> Option<HashMap<String, String>> {
    let keys: Vec<String> = scalars
        .iter()
        .chain(wanted)
        .map(|k| format!("{arch}.{k}"))
        .collect();
    let arrays = read_arrays(path, &keys).ok()?;
    let per_layer = scalars
        .iter()
        .any(|k| arrays.contains_key(&format!("{arch}.{k}")));
    (!per_layer).then_some(arrays)
}

/// Whether every dense dimension `model_dims` reads is a scalar in the file.
/// llama.cpp reports layer 0 for a per-layer head-count array and its string
/// map omits arrays, so the dense estimate alone could undercount; an
/// unreadable file is not proof of scalars and refuses too.
fn dense_scalars_in_file(model: &LlamaModel, path: &Path) -> bool {
    model
        .meta_val_str("general.architecture")
        .is_ok_and(|arch| scalar_only(path, &arch, &DENSE_KEYS, &[]).is_some())
}

/// `{arch}.{key}` metadata reader.
struct Meta<'a> {
    model: &'a LlamaModel,
    arch: String,
}

impl Meta<'_> {
    fn raw(&self, key: &str) -> Option<String> {
        self.model
            .meta_val_str(&format!("{}.{key}", self.arch))
            .ok()
    }

    fn scalar(&self, key: &str) -> Option<u64> {
        self.raw(key).and_then(|v| v.trim().parse::<u64>().ok())
    }

    /// Present but not a scalar integer (per-layer array, garbage).
    fn malformed(&self, key: &str) -> bool {
        self.raw(key)
            .is_some_and(|v| v.trim().parse::<u64>().is_err())
    }
}

/// Advice for a context refused after the weights loaded; empty unless the
/// model has experts and this placement put some on the device.
pub(super) fn late_refusal_advice(
    model: &LlamaModel,
    placement: MoeExpertPlacement,
) -> &'static str {
    let experts = model
        .meta_val_str("general.architecture")
        .and_then(|arch| model.meta_val_str(&format!("{arch}.expert_count")))
        .is_ok_and(|n| n.trim() != "0");
    advice_for(placement, experts)
}

fn advice_for(placement: MoeExpertPlacement, experts: bool) -> &'static str {
    if experts && placement != MoeExpertPlacement::Cpu {
        "; keep more experts in host memory: a larger N in GG_CORE_MOE_EXPERTS=cpu:N, or cpu"
    } else {
        ""
    }
}

/// Any unmodelled allocation key present, whatever its value.
fn has_unmodelled(raw: impl Fn(&str) -> Option<String>) -> bool {
    UNMODELLED_KEYS.iter().any(|key| raw(key).is_some())
}

fn moe_estimate(model: &LlamaModel, path: &Path, shape: &ContextShape) -> Option<usize> {
    let arch = model.meta_val_str("general.architecture").ok()?;
    let both: Vec<&str> = DENSE_KEYS
        .iter()
        .chain(&MOE_KEYS)
        .chain(&UNMODELLED_KEYS)
        .copied()
        .collect();
    scalar_only(path, &arch, &both, &[])?;
    let meta = Meta { model, arch };
    if has_unmodelled(|key| meta.raw(key)) {
        return None;
    }
    let malformed = DENSE_KEYS
        .iter()
        .chain(&MOE_KEYS)
        .any(|k| meta.malformed(k));
    if malformed || model.is_recurrent() || model.is_hybrid() {
        return None;
    }
    let moe = moe_shape(|key| meta.scalar(key))?;
    let base = model_dims(model);
    let n_ff = moe.rows(base.n_embd)?.checked_add(base.n_ff.unwrap_or(0))?;
    let dims = ModelDims {
        n_ff: Some(n_ff),
        unsupported: false,
        ..base
    };
    let bytes = working_memory_estimate(&dims, shape);
    (bytes != usize::MAX).then_some(bytes)
}
#[cfg(test)]
#[path = "offload_moe_tests.rs"]
mod tests;
