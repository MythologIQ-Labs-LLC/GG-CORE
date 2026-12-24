//! Identity eligibility of a registered llama.cpp device: the single
//! definition shared by serving placement (`offload_devices.rs`) and the
//! boot-time availability report (`models/accelerator_availability.rs`).
use llama_cpp_2::{LlamaBackendDevice, LlamaBackendDeviceType};

pub(crate) fn eligible(device: &LlamaBackendDevice, cuda: bool, metal: bool) -> bool {
    matches!(
        device.device_type,
        LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
    ) && ((cuda && device.backend.eq_ignore_ascii_case("CUDA"))
        // ggml registry names: GGML_CUDA_NAME "CUDA", GGML_METAL_NAME "MTL".
        || (metal && device.backend.eq_ignore_ascii_case("MTL")))
}
