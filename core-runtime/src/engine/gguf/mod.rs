//! GGUF inference backend using llama-cpp-rs.
//!
//! Provides text generation models via llama.cpp bindings.

#[cfg(all(feature = "gguf", feature = "advanced"))]
pub mod adaptive_speculative;
#[cfg(feature = "gguf")]
pub mod backend;
#[cfg(feature = "gguf")]
mod backend_speculative;
#[cfg(any(test, feature = "gguf"))]
pub(crate) mod context_pool;
#[cfg(any(test, feature = "gguf"))]
pub(crate) mod context_refill;
mod detokenize;
#[cfg(feature = "gguf")]
pub(crate) mod device_eligibility;
#[cfg(feature = "gguf")]
mod execute;
#[cfg(feature = "gguf")]
mod execute_structured;
mod flash_attn_policy;
mod generator;
#[cfg(feature = "gguf")]
mod generator_pool;
#[cfg(feature = "gguf")]
mod generator_speculative;
#[cfg(all(feature = "gguf", feature = "advanced"))]
mod generator_speculative_run;
#[cfg(feature = "gguf")]
mod offload;
#[cfg(any(test, feature = "gguf"))]
mod offload_moe_pattern;
mod offload_moe_policy;
pub(crate) mod offload_projection;
#[cfg(feature = "gguf")]
mod phase_metrics;
#[cfg(feature = "gguf")]
mod prefill;
#[cfg(feature = "gguf")]
mod prefill_schedule;
#[cfg(feature = "gguf")]
pub mod prepared_context;
#[cfg(feature = "gguf")]
mod prepared_context_prefix;
#[cfg(feature = "gguf")]
mod prepared_context_reuse;
#[cfg(all(feature = "gguf", feature = "advanced"))]
mod speculative_lease;
#[cfg(all(feature = "gguf", feature = "advanced"))]
mod speculative_lease_adapters;
mod speculative_mode;
#[cfg(all(feature = "gguf", feature = "advanced"))]
pub mod speculative_session;
#[cfg(feature = "gguf")]
mod stop_observe;
#[cfg(all(test, feature = "gguf"))]
pub(crate) mod test_fixture;
pub mod threads;
pub mod working_memory;
pub mod working_memory_hybrid;
mod working_memory_hybrid_meta;
mod working_memory_kv;

#[cfg(all(feature = "gguf", feature = "advanced"))]
pub use adaptive_speculative::{GgufBlockDraftModel, GgufTargetVerifier};
#[cfg(feature = "gguf")]
pub use backend::LlamaBackendInner;
#[cfg(feature = "gguf")]
pub use context_pool::PoolStatus;
pub use flash_attn_policy::FlashAttentionPolicy;
pub use generator::GgufGenerator;
#[cfg(all(feature = "gguf", feature = "advanced"))]
pub use generator_speculative_run::SpeculativeRun;
pub use offload_moe_policy::MoeExpertPlacement;
#[cfg(feature = "gguf")]
pub use prepared_context_reuse::ReuseScope;
pub use speculative_mode::SpeculativeMode;
#[cfg(all(feature = "gguf", feature = "advanced"))]
pub use speculative_session::GgufSpeculativeSession;
pub use working_memory_kv::KvCacheKind;

use std::path::Path;
use std::sync::Arc;

use crate::engine::{InferenceError, Model};

/// Configuration for GGUF model loading.
#[derive(Debug, Clone)]
pub struct GgufConfig {
    /// Number of threads for inference (0 = auto).
    pub n_threads: u32,
    /// Context size for generation (max tokens in context window).
    pub n_ctx: u32,
    /// Number of layers to offload to GPU (0 = CPU only).
    pub n_gpu_layers: u32,
    /// Contexts `GgufGenerator::load` prepares (unadmitted path only; the
    /// admitted load path sizes the pool from its worker/limits policy).
    pub n_contexts: u32,
    /// llama.cpp flash-attention policy (default `Auto`); `Enabled` requires
    /// `n_gpu_layers > 0`.
    pub flash_attn: FlashAttentionPolicy,
    /// Routed MoE expert placement under GPU offload (default `Gpu`, the
    /// unchanged llama.cpp placement); `Cpu` and `CpuBlocks` require
    /// gguf-cuda + offload.
    pub moe_experts: MoeExpertPlacement,
    /// K/V cache element type (default `F16`); `Q8_0` needs flash attention
    /// not `Disabled` (llama.cpp forces `Auto` on for a quantized V cache).
    pub kv_type: KvCacheKind,
    /// Per-slot prefix KV reuse (default off). Reuse also needs a caller
    /// scope on each request (`GgufGenerator::generate_scoped`).
    pub prefix_cache: bool,
}

impl Default for GgufConfig {
    fn default() -> Self {
        Self {
            n_threads: 0,    // Auto-detect
            n_ctx: 2048,     // Default context
            n_gpu_layers: 0, // CPU only for sandbox
            n_contexts: 1,
            flash_attn: FlashAttentionPolicy::Auto,
            moe_experts: MoeExpertPlacement::Gpu,
            kv_type: KvCacheKind::F16,
            prefix_cache: false,
        }
    }
}

/// Load a GGUF model's weights from a file path using llama-cpp-2.
///
/// The returned model is **unprepared**: it has no context until
/// `Model::prepare_slots` runs after the caller reserved the slot bytes
/// (`models::model_prepare`, plan v4 §6). Serving it before then fails
/// explicitly.
///
/// # Errors
/// Returns error if model file is missing, invalid, or fails to load.
#[cfg(feature = "gguf")]
pub fn load_gguf_model(
    path: &Path,
    model_id: &str,
    config: &GgufConfig,
) -> Result<Arc<dyn Model>, InferenceError> {
    if !path.exists() {
        return Err(InferenceError::ModelError(format!(
            "model file not found: {}",
            path.display()
        )));
    }
    let generator = GgufGenerator::load_unprepared(model_id.to_string(), path, config)?;
    Ok(Arc::new(generator))
}

/// Stub for non-gguf builds.
#[cfg(not(feature = "gguf"))]
pub fn load_gguf_model(
    _path: &Path,
    _model_id: &str,
    _config: &GgufConfig,
) -> Result<Arc<dyn Model>, InferenceError> {
    Err(InferenceError::ModelError(
        "GGUF support not compiled in. Enable 'gguf' feature.".into(),
    ))
}

/// Raw `(free, total)` of the one local offload device for the adaptive VRAM
/// gate (`engine::gpu_admission::device_headroom`, which holds the allocation
/// gate). The process backend is obtained first; any failure, zero devices
/// or several devices read `None`.
#[cfg(feature = "gguf")]
pub(crate) fn single_offload_device_memory() -> Option<(usize, usize)> {
    backend::process_backend().ok()?;
    offload::single_device_memory().ok().flatten()
}

/// Validate that a file has the GGUF magic bytes.
pub fn is_valid_gguf(path: &Path) -> Result<bool, std::io::Error> {
    use std::fs::File;
    use std::io::Read;

    const GGUF_MAGIC: [u8; 4] = [0x47, 0x47, 0x55, 0x46]; // "GGUF"

    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)?;
    Ok(magic == GGUF_MAGIC)
}
