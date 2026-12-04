//! Pre-weight GPU admission (review note N2), run under the shared GPU
//! allocation gate before llama.cpp allocates any weight.
//!
//! 1. A `no_alloc` llama.cpp load with the *same* device binding, layer
//!    count and MoE override reads the model metadata (layer count and the
//!    context working-memory dimensions) without allocating tensor data.
//! 2. The file's tensor directory gives upper-bound byte extents.
//! 3. `offload_projection` applies llama.cpp's layer placement rule.
//! 4. Weights + op-offload staging + one context must fit each eligible
//!    device under the shared reserve predicate, or the load refuses.
//!
//! The post-weight context check in `offload::load_weights` stays as the
//! second line. Neither is a hardware guarantee: external processes can
//! still change free VRAM, and native qualification is pending.

use std::path::Path;

use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::LlamaModel;

use super::super::offload_projection::{device_demand, gguf_dir, project, Placement};
use super::super::GgufConfig;
use crate::engine::InferenceError;

fn refused(reason: impl std::fmt::Display) -> InferenceError {
    InferenceError::ModelError(format!(
        "pre-weight GPU projection refused before allocation: {reason}"
    ))
}

/// Refuse a GPU load whose projected device demand cannot fit.
pub(super) fn preflight_weights(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
) -> Result<usize, InferenceError> {
    let (n_layer, context_bytes) = probe_metadata(backend, path, config)?;
    let tensors = gguf_dir::read_tensor_extents(path).map_err(refused)?;
    let placement = Placement {
        n_layer,
        n_gpu_layers: config.n_gpu_layers,
        moe_experts: config.moe_experts,
    };
    let projection = project(&tensors, &placement).ok_or_else(|| refused("weight sum overflow"))?;
    let demand = device_demand(&projection, context_bytes)
        .ok_or_else(|| refused("unbounded context estimate or demand overflow"))?;
    tracing::info!(
        target: "gg_core::gpu_admission",
        device_weight_bytes = projection.device_bytes,
        host_expert_bytes = projection.host_expert_bytes,
        staging_bytes = projection.staging_bytes,
        context_bytes,
        demand,
        "pre-weight GPU projection"
    );
    super::check_context_memory(demand).map_err(|error| match error {
        InferenceError::ModelError(message) => refused(message),
        other => other,
    })?;
    usize::try_from(projection.staging_bytes).map_err(|_| refused("staging estimate overflow"))
}

/// Layer count and one context's estimate from a `no_alloc` metadata load.
fn probe_metadata(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
) -> Result<(u32, usize), InferenceError> {
    let params = super::devices::model_params(backend, config.n_gpu_layers, config.moe_experts)?
        .with_no_alloc(true);
    let probe = LlamaModel::load_from_file(backend, path, &params)
        .map_err(|e| refused(format!("no_alloc metadata probe failed: {e}")))?;
    let (_, context_bytes) = super::moe::context_for(&probe, config);
    Ok((probe.n_layer(), context_bytes))
}
