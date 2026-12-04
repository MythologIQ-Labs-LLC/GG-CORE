//! Pre-weight GPU admission (review note N2), run under the shared GPU
//! allocation gate before llama.cpp allocates any weight.
//!
//! 1. A `no_alloc` llama.cpp load with the *same* device binding, layer
//!    count and MoE override reads the model metadata (layer count and the
//!    context working-memory dimensions) without allocating tensor data.
//! 2. The file's tensor directory gives upper-bound byte extents.
//! 3. `offload_projection` applies llama.cpp's layer placement rule.
//! 4. Project the explicit layer split; each device must fit its projected
//!    weights plus the full staging and context allowance under the reserve.
//!
//! The post-weight context check in `offload::load_weights` stays as the
//! second line. Neither is a hardware guarantee: external processes can
//! still change free VRAM, and native qualification is pending.

use std::path::Path;

use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::LlamaModel;

use super::super::offload_projection::{
    context_with_staging, gguf_dir, project, project_split_demand, Placement,
};
use super::devices::DeviceBinding;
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
    binding: &DeviceBinding,
) -> Result<usize, InferenceError> {
    let (n_layer, context_bytes) = probe_metadata(backend, path, config, binding)?;
    let tensors = gguf_dir::read_tensor_extents(path).map_err(refused)?;
    let placement = Placement {
        n_layer,
        n_gpu_layers: config.n_gpu_layers,
        moe_experts: config.moe_experts,
    };
    let projection = project(&tensors, &placement).ok_or_else(|| refused("weight sum overflow"))?;
    let staging = usize::try_from(projection.staging_bytes)
        .map_err(|_| refused("staging estimate overflow"))?;
    let slot = context_with_staging(context_bytes, staging)
        .ok_or_else(|| refused("unbounded context estimate or demand overflow"))?;
    let demands = project_split_demand(&tensors, &placement, &binding.shares, slot)
        .ok_or_else(|| refused("unbounded device-specific projection"))?;
    tracing::info!(
        target: "gg_core::gpu_admission",
        device_weight_bytes = projection.device_bytes,
        host_expert_bytes = projection.host_expert_bytes,
        staging_bytes = projection.staging_bytes,
        context_bytes,
        device_demands = ?demands,
        "pre-weight GPU projection"
    );
    let memory = binding.memory_snapshot()?;
    if demands.len() != memory.len() {
        return Err(refused("GPU projection count mismatch"));
    }
    for (demand, reading) in demands.into_iter().zip(memory) {
        crate::engine::gpu_admission::admit_gpu_working_set(demand, &[reading])
            .map_err(refused)?;
    }
    Ok(staging)
}

/// Layer count and one context's estimate from a `no_alloc` metadata load.
fn probe_metadata(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
    binding: &DeviceBinding,
) -> Result<(u32, usize), InferenceError> {
    let params = super::devices::model_params(
        backend,
        config.n_gpu_layers,
        config.moe_experts,
        Some(binding),
    )?
    .with_no_alloc(true);
    let probe = LlamaModel::load_from_file(backend, path, &params)
        .map_err(|e| refused(format!("no_alloc metadata probe failed: {e}")))?;
    let (_, context_bytes) = super::moe::context_for(&probe, config);
    Ok((probe.n_layer(), context_bytes))
}
