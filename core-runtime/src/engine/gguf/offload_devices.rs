//! Restrict native inference placement to compiled local GPU registries.
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::{
    list_llama_ggml_backend_devices, max_devices, LlamaBackendDevice, LlamaBackendDeviceType,
};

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

/// CPU preserves its existing parameters; GPU requests explicitly bind local
/// indices instead of accepting the native library's implicit placement.
pub(super) fn model_params(
    backend: &LlamaBackend,
    layers: u32,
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
    let ids: Vec<_> = discover()?.iter().map(|d| d.index).collect();
    if ids.len() > max_devices() {
        return Err(InferenceError::ModelError(
            "native GPU device list exceeds backend capacity".into(),
        ));
    }
    params
        .with_devices(&ids)
        .map_err(|e| InferenceError::ModelError(format!("GPU device binding refused: {e}")))
}

/// Fresh samples from the same registry allowlist as model placement.
/// The native registry is assumed stable; native proof of that assumption
/// and exact placement is still required.
pub(super) fn memory_snapshot() -> Result<Vec<(usize, usize)>, InferenceError> {
    Ok(discover()?
        .into_iter()
        .map(|d| (d.memory_free, d.memory_total))
        .collect())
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
