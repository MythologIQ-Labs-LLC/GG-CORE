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
    let (n_layer, context_bytes, split_eligible) = probe_metadata(backend, path, config, binding)?;
    let tensors = gguf_split::read_model_extents(path).map_err(refused)?;
    let placement = Placement {
        n_layer,
        n_gpu_layers: config.n_gpu_layers,
        moe_experts: config.moe_experts,
    };
    let projection = project(&tensors, &placement).ok_or_else(|| refused("weight sum overflow"))?;
    check_expert_split(&tensors, &placement, &projection, binding.shares.len()).map_err(refused)?;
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
    admit(&demands, &binding.memory_snapshot()?, |fits| {
        moe_fit::hint(&tensors, &placement, context_bytes, fits)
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

/// Refuse expert placements the projection does not cover: experts on more
/// than one device (llama.cpp may then keep several copies of the scheduler
/// inputs), and a block split that would silently move nothing.
fn check_expert_split(
    tensors: &[TensorExtent],
    placement: &Placement,
    projection: &WeightProjection,
    devices: usize,
) -> Result<(), &'static str> {
    if placement.moe_experts == MoeExpertPlacement::Cpu || !moe_fit::has_experts(tensors) {
        return Ok(());
    }
    if devices > 1 {
        return Err("MoE experts on the GPU support one device; use GG_CORE_MOE_EXPERTS=cpu");
    }
    if placement.moe_experts != MoeExpertPlacement::Gpu && projection.host_expert_bytes == 0 {
        return Err("GG_CORE_MOE_EXPERTS=cpu:N moves no expert tensor at this GPU layer count");
    }
    Ok(())
}

/// Admit every device's demand; a one-device refusal carries the expert hint.
fn admit(
    demands: &[usize],
    memory: &[(usize, usize)],
    hint: impl Fn(&dyn Fn(usize) -> bool) -> String,
) -> Result<(), InferenceError> {
    use crate::engine::gpu_admission::admit_gpu_working_set;
    if demands.len() != memory.len() {
        return Err(refused("GPU projection count mismatch"));
    }
    for (demand, reading) in demands.iter().zip(memory) {
        admit_gpu_working_set(*demand, &[*reading]).map_err(|reason| {
            let split = match memory {
                [one] => hint(&|need| admit_gpu_working_set(need, &[*one]).is_ok()),
                _ => String::new(),
            };
            refused(format!("{reason}{split}"))
        })?;
    }
    Ok(())
}

/// Layer count and one context's estimate from a `no_alloc` metadata load.
fn probe_metadata(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
    binding: &DeviceBinding,
) -> Result<(u32, usize, bool), InferenceError> {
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
    Ok((n_layer, context_bytes, eligible))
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

    fn experts() -> Vec<TensorExtent> {
        let blocks = (0..3).map(|b| TensorExtent {
            name: format!("blk.{b}.ffn_up_exps.weight"),
            bytes: GIB as u64,
        });
        blocks.collect()
    }

    fn check(split: MoeExpertPlacement, layers: u32, devices: usize) -> Result<(), &'static str> {
        let placement = Placement {
            n_layer: 3,
            n_gpu_layers: layers,
            moe_experts: split,
        };
        let projection = project(&experts(), &placement).unwrap();
        check_expert_split(&experts(), &placement, &projection, devices)
    }

    #[test]
    fn experts_on_several_devices_and_no_op_splits_refuse() {
        use MoeExpertPlacement::{Cpu, CpuBlocks, Gpu};
        assert!(check(Gpu, 4, 1).is_ok() && check(Gpu, 4, 2).is_err());
        assert!(check(CpuBlocks(1), 4, 1).is_ok() && check(CpuBlocks(1), 4, 2).is_err());
        assert!(check(Cpu, 4, 2).is_ok());
        // Two layers: output and block 2. Splits up to 2 move nothing.
        assert!(check(CpuBlocks(2), 2, 1).is_err());
        assert!(check(CpuBlocks(3), 2, 1).is_ok());
    }

    #[test]
    fn a_dense_model_is_not_subject_to_expert_rules() {
        let placement = Placement {
            n_layer: 3,
            n_gpu_layers: 4,
            moe_experts: MoeExpertPlacement::CpuBlocks(1),
        };
        let none = WeightProjection::default();
        assert!(check_expert_split(&[], &placement, &none, 2).is_ok());
    }

    #[test]
    fn a_refusal_carries_the_hint_judged_by_the_same_admission_rule() {
        let memory = [(8 * GIB, 10 * GIB)];
        let hint = |fits: &dyn Fn(usize) -> bool| format!(" [{} {}]", fits(7 * GIB), fits(8 * GIB));
        assert!(admit(&[7 * GIB], &memory, hint).is_ok());
        let refusal = admit(&[8 * GIB], &memory, hint).unwrap_err().to_string();
        assert!(refusal.ends_with("[true false]"), "{refusal}");
        assert!(admit(&[GIB, GIB], &memory, hint).is_err(), "count mismatch");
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
