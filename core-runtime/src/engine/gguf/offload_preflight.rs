//! Pre-weight GPU admission (review note N2), run under the shared GPU
//! allocation gate before llama.cpp allocates any weight.
//!
//! 1. A `no_alloc` llama.cpp load with the *same* device binding, layer
//!    count and MoE override reads the model metadata (layer count and the
//!    context working-memory dimensions) without allocating tensor data.
//! 2. The tensor directories of every file of the model (all files of a
//!    split GGUF, `offload_gguf_split.rs`) give upper-bound byte extents.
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

use super::super::offload_projection::gguf_dir::TensorExtent;
use super::super::offload_projection::{
    context_with_staging, device_demand, gguf_split, moe_fit, project, project_split_demand,
    Placement, WeightProjection,
};
use super::super::{GgufConfig, MoeExpertPlacement};
use super::devices::DeviceBinding;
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
    let (n_layer, blocks, context_bytes, split_eligible) =
        probe_metadata(backend, path, config, binding)?;
    let tensors = gguf_split::read_model_extents(path).map_err(refused)?;
    let placement = Placement {
        n_layer,
        n_gpu_layers: config.n_gpu_layers,
        moe_experts: config.moe_experts,
    };
    let projection = project(&tensors, &placement).ok_or_else(|| refused("weight sum overflow"))?;
    moe_fit::check_split(&tensors, &placement, blocks, binding.shares.len()).map_err(refused)?;
    let (staging, demands) = device_demands(
        &tensors,
        &placement,
        &projection,
        context_bytes,
        split_eligible,
        binding,
    )?;
    tracing::info!(
        target: "gg_core::gpu_admission",
        device_weight_bytes = projection.device_bytes,
        host_expert_bytes = projection.host_expert_bytes,
        staging_bytes = projection.staging_bytes,
        context_bytes,
        split_eligible,
        device_demands = ?demands,
        "pre-weight GPU projection"
    );
    admit(&demands, &binding.memory_snapshot()?, |reading| {
        let read = crate::engine::gpu_physical::physical_free;
        moe_fit::hint(&tensors, &placement, blocks, context_bytes, reading, read)
    })?;
    Ok(staging)
}

/// Per-context staging and every bound device's demand.
fn device_demands(
    tensors: &[TensorExtent],
    placement: &Placement,
    projection: &WeightProjection,
    context_bytes: usize,
    split_eligible: bool,
    binding: &DeviceBinding,
) -> Result<(usize, Vec<usize>), InferenceError> {
    let staging = usize::try_from(projection.staging_bytes)
        .map_err(|_| refused("staging estimate overflow"))?;
    let slot = context_with_staging(context_bytes, staging)
        .ok_or_else(|| refused("unbounded context estimate or demand overflow"))?;
    let demands = if split_eligible {
        project_split_demand(tensors, placement, &binding.shares, slot)
            .ok_or_else(|| refused("unbounded device-specific projection"))?
    } else {
        // Unknown architectures, MoE and effective/total layer-count mismatch
        // keep the established conservative all-device demand.
        let full = device_demand(projection, context_bytes)
            .ok_or_else(|| refused("unbounded conservative projection"))?;
        vec![full; binding.shares.len()]
    };
    Ok((staging, demands))
}

/// Admit every device's demand; a one-device refusal carries the expert hint.
fn admit(
    demands: &[usize],
    memory: &[(usize, usize)],
    hint: impl Fn((usize, usize)) -> String,
) -> Result<(), InferenceError> {
    use crate::engine::gpu_admission::admit_gpu_working_set;
    if demands.len() != memory.len() {
        return Err(refused("GPU projection count mismatch"));
    }
    for (demand, reading) in demands.iter().zip(memory) {
        admit_gpu_working_set(*demand, &[*reading]).map_err(|reason| {
            let split = match memory {
                [one] => hint(*one),
                _ => String::new(),
            };
            refused(format!("{reason}{split}"))
        })?;
    }
    Ok(())
}

/// Effective layer count, the file's block count (`n_layer_all`), one
/// context's estimate and split eligibility from a `no_alloc` metadata load.
fn probe_metadata(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
    binding: &DeviceBinding,
) -> Result<(u32, Option<u32>, usize, bool), InferenceError> {
    let params = super::devices::model_params(
        backend,
        config.n_gpu_layers,
        config.moe_experts,
        Some(binding),
    )?
    .with_no_alloc(true);
    let probe = LlamaModel::load_from_file(backend, path, &params)
        .map_err(|e| refused(format!("no_alloc metadata probe failed: {e}")))?;
    let (_, context_bytes) = super::moe::context_for(&probe, path, config);
    let n_layer = probe.n_layer();
    let arch = probe.meta_val_str("general.architecture").ok();
    let total = arch.as_ref().and_then(|arch| {
        probe
            .meta_val_str(&format!("{arch}.block_count"))
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
    });
    let eligible = split_projection_eligible(arch.as_deref(), n_layer, total)
        && config.moe_experts == MoeExpertPlacement::Gpu;
    Ok((n_layer, total, context_bytes, eligible))
}

/// The pinned native implementation uses n_layer_all, whereas the Rust
/// accessor reports effective layers. Never distribute weights on an
/// unmatched or unknown architecture. Extend the allowlist only with an
/// audited native tensor placement rule and corresponding qualification.
fn split_projection_eligible(arch: Option<&str>, effective: u32, total: Option<u32>) -> bool {
    matches!(arch, Some("llama" | "qwen2")) && effective > 0 && total == Some(effective)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: usize = 1 << 30;

    #[test]
    fn a_one_device_refusal_carries_the_hint_for_its_reading() {
        let memory = [(8 * GIB, 10 * GIB)];
        let hint = |(free, total): (usize, usize)| format!(" [{} {}]", free / GIB, total / GIB);
        assert!(admit(&[7 * GIB], &memory, hint).is_ok());
        let refusal = admit(&[8 * GIB], &memory, hint).unwrap_err().to_string();
        assert!(refusal.ends_with("[8 10]"), "{refusal}");
        assert!(admit(&[GIB, GIB], &memory, hint).is_err(), "count mismatch");
        let pair = [memory[0], memory[0]];
        let two = admit(&[8 * GIB, GIB], &pair, hint).unwrap_err().to_string();
        assert!(!two.contains('['), "{two}");
    }

    #[test]
    fn unknown_or_mtp_layer_counts_keep_full_conservative_demand() {
        assert!(split_projection_eligible(Some("llama"), 32, Some(32)));
        assert!(split_projection_eligible(Some("qwen2"), 24, Some(24)));
        assert!(!split_projection_eligible(Some("qwen2"), 24, Some(25)));
        assert!(!split_projection_eligible(Some("qwen2"), 24, None));
        assert!(!split_projection_eligible(Some("other"), 24, Some(24)));
        assert!(!split_projection_eligible(None, 24, Some(24)));
    }
}
