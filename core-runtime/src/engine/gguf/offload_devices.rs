//! Restrict native inference placement to compiled local GPU registries.
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::params::{LlamaModelParams, LlamaSplitMode};
use llama_cpp_2::{
    list_llama_ggml_backend_devices, max_devices, LlamaBackendDevice, LlamaBackendDeviceType,
};

use super::super::offload_moe_policy::MOE_EXPERT_TENSOR_PATTERN;
use super::super::MoeExpertPlacement;
use crate::engine::InferenceError;

fn eligible(device: &LlamaBackendDevice, cuda: bool, metal: bool) -> bool {
    matches!(
        device.device_type,
        LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
    ) && ((cuda && device.backend.eq_ignore_ascii_case("CUDA"))
        // ggml registry names: GGML_CUDA_NAME "CUDA", GGML_METAL_NAME "MTL".
        || (metal && device.backend.eq_ignore_ascii_case("MTL")))
}

fn local_devices(
    devices: Vec<LlamaBackendDevice>,
    cuda: bool,
    metal: bool,
) -> Result<Vec<LlamaBackendDevice>, InferenceError> {
    let mut selected = Vec::new();
    for device in devices.into_iter().filter(|d| eligible(d, cuda, metal)) {
        if selected
            .iter()
            .any(|d: &LlamaBackendDevice| d.index == device.index)
        {
            return Err(InferenceError::ModelError(
                "duplicate native GPU index; refusing offload".into(),
            ));
        }
        selected.push(device);
    }
    if selected.is_empty() {
        return Err(InferenceError::ModelError(
            "no compiled local CUDA/Metal GPU device; refusing CPU fallback".into(),
        ));
    }
    Ok(selected)
}

fn discover() -> Result<Vec<LlamaBackendDevice>, InferenceError> {
    local_devices(
        list_llama_ggml_backend_devices(),
        cfg!(feature = "gguf-cuda"),
        cfg!(all(feature = "gguf-metal", target_os = "macos")),
    )
}

/// Keep routed MoE expert tensors in host memory (`MoeExpertPlacement::Cpu`)
/// with one llama.cpp CPU buffer-type override; `Gpu` adds nothing.
///
/// `LlamaModelParams` is `Unpin`, so `Pin::new` is sound. The override list
/// is a heap `Vec` and the pattern is `'static`, so moving the params later
/// (for example through `with_no_alloc`) keeps both pointers valid.
pub(super) fn apply_moe_placement(
    mut params: LlamaModelParams,
    placement: MoeExpertPlacement,
) -> LlamaModelParams {
    if placement == MoeExpertPlacement::Cpu {
        std::pin::Pin::new(&mut params).add_cpu_buft_override(MOE_EXPERT_TENSOR_PATTERN);
    }
    params
}

/// CPU preserves its existing parameters; GPU requests explicitly bind local
/// indices instead of accepting the native library's implicit placement.
pub(super) fn model_params(
    backend: &LlamaBackend,
    layers: u32,
    moe_experts: MoeExpertPlacement,
    binding: Option<&DeviceBinding>,
) -> Result<LlamaModelParams, InferenceError> {
    let params = LlamaModelParams::default().with_n_gpu_layers(layers);
    if layers == 0 {
        return Ok(params);
    }
    if !backend.supports_gpu_offload() {
        return Err(InferenceError::ModelError(
            "native GPU offload unsupported; refusing CPU fallback".into(),
        ));
    }
    let binding = binding.ok_or_else(|| InferenceError::ModelError("missing GPU binding".into()))?;
    let ids: Vec<_> = binding.devices.iter().map(|d| d.index).collect();
    if ids.len() > max_devices() {
        return Err(InferenceError::ModelError(
            "native GPU device list exceeds backend capacity".into(),
        ));
    }
    let params = params
        .with_devices(&ids)
        .and_then(|p| p.with_split_mode(LlamaSplitMode::Layer).with_tensor_split(&binding.shares))
        .map_err(|e| InferenceError::ModelError(format!("GPU device binding refused: {e}")))?;
    Ok(apply_moe_placement(params, moe_experts))
}

/// Exact ordered registry identities and explicit native layer-split shares.
/// The shares never change between metadata probe, load and context allocation.
pub(in crate::engine::gguf) struct DeviceBinding {
    devices: Vec<LlamaBackendDevice>,
    pub(in crate::engine::gguf) shares: Vec<f32>,
}

impl DeviceBinding {
    pub(in crate::engine::gguf) fn capture() -> Result<Self, InferenceError> {
        Self::from_devices(discover()?)
    }

    fn from_devices(devices: Vec<LlamaBackendDevice>) -> Result<Self, InferenceError> {
        let shares = devices.iter().map(|d| {
            let capacity = d.memory_free.checked_sub(
                crate::engine::gpu_admission::device_reserve(d.memory_total),
            ).filter(|n| *n > 0 && d.memory_free <= d.memory_total)
                .ok_or_else(|| InferenceError::ModelError("invalid or exhausted GPU capacity".into()))?;
            Ok(capacity as f32)
        }).collect::<Result<Vec<_>, InferenceError>>()?;
        if shares.is_empty() || shares.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(InferenceError::ModelError("invalid GPU split shares".into()));
        }
        Ok(Self { devices, shares })
    }

    /// Validate the captured identity against fresh readings, in order.
    /// A changed registry cannot silently redirect allocations.
    fn sample(&self, current: Vec<LlamaBackendDevice>) -> Result<Vec<(usize, usize)>, InferenceError> {
        if current.len() != self.devices.len() || self.devices.iter().zip(&current).any(|(a, b)| {
            a.index != b.index || a.name != b.name || a.description != b.description
                || a.backend != b.backend || a.device_type != b.device_type
                || a.memory_total != b.memory_total
        }) {
            return Err(InferenceError::ModelError("GPU binding identity changed; refusing allocation".into()));
        }
        Ok(current.iter().map(|d| (d.memory_free, d.memory_total)).collect())
    }

    pub(in crate::engine::gguf) fn memory_snapshot(&self) -> Result<Vec<(usize, usize)>, InferenceError> {
        self.sample(discover()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(index: usize, registry: &str, kind: LlamaBackendDeviceType) -> LlamaBackendDevice {
        LlamaBackendDevice {
            index,
            name: format!("device{index}"),
            description: String::new(),
            backend: registry.into(),
            memory_total: 1024,
            memory_free: 512,
            device_type: kind,
        }
    }

    #[test]
    fn only_compiled_local_registries_are_selected() {
        use LlamaBackendDeviceType::{Cpu, Gpu, IntegratedGpu};
        let devices = vec![
            device(0, "CPU", Cpu),
            device(1, "RPC", Gpu),
            device(2, "CUDA", Gpu),
            device(3, "MTL", Gpu),
            device(6, "Metal", Gpu),
            device(7, "CUDA", IntegratedGpu),
            device(4, "Vulkan", Gpu),
            device(5, "CUDA", Cpu),
        ];
        for (cuda, metal, expected) in [
            // "Metal" (index 6) is not the ggml registry name and must not match.
            (true, false, vec![2, 7]),
            (false, true, vec![3]),
            (true, true, vec![2, 3, 7]),
        ] {
            let actual: Vec<_> = local_devices(devices.clone(), cuda, metal)
                .unwrap()
                .iter()
                .map(|d| d.index)
                .collect();
            assert_eq!(actual, expected);
        }
        assert!(local_devices(devices, false, false).is_err());
    }

    #[test]
    fn cpu_expert_placement_carries_exactly_the_upstream_override() {
        let pattern = MOE_EXPERT_TENSOR_PATTERN.to_string_lossy().into_owned();
        let cpu = apply_moe_placement(LlamaModelParams::default(), MoeExpertPlacement::Cpu);
        assert_eq!(cpu.tensor_buft_override_patterns(), vec![pattern.clone()]);
        // Moving the params (as the no_alloc probe does) keeps the override.
        let moved = cpu.with_no_alloc(true);
        assert_eq!(moved.tensor_buft_override_patterns(), vec![pattern]);
        let gpu = apply_moe_placement(LlamaModelParams::default(), MoeExpertPlacement::Gpu);
        assert!(gpu.tensor_buft_override_patterns().is_empty());
    }

    #[test]
    fn missing_or_ambiguous_devices_refuse() {
        use LlamaBackendDeviceType::Gpu;
        assert!(local_devices(vec![], true, false).is_err());
        assert!(local_devices(vec![device(1, "RPC", Gpu)], true, false).is_err());
        assert!(local_devices(
            vec![device(1, "CUDA", Gpu), device(1, "CUDA", Gpu)],
            true,
            false
        )
        .is_err());
    }
}
