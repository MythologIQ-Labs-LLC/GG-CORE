//! Explicit native GGUF accelerator observation for offline diagnostics.
//!
//! Enumeration describes devices registered with llama.cpp in this process.
//! It is not a model-placement receipt, physical device identity, driver
//! attestation, proof of inference, or available admission budget. Never
//! call this on a selection or any other request. The only automatic caller
//! is `accelerator_availability`: at most once at daemon boot, only when GPU
//! offload is configured, before the environment identity is recorded.
//!
//! Nothing lists devices after boot, except the adaptive VRAM gate, when the
//! operator enabled it and offload is configured (#137). That gate does not
//! call this probe: it reads one device's free memory through
//! `engine::gpu_admission::device_headroom`, as an advisory reading only.

use serde::Serialize;

#[cfg(any(
    feature = "gguf-cuda",
    all(feature = "gguf-metal", target_os = "macos")
))]
const MAX_REPORTED_DEVICES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeStatus {
    NativeGpuPathNotCompiled,
    InitializationFailed,
    OffloadUnsupported,
    NoRegisteredGpu,
    TooManyDevices,
    Observed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedDeviceKind {
    Gpu,
    IntegratedGpu,
}

/// Point-in-time, backend-reported memory; not a reservation. An integrated
/// GPU may share host RAM. The ordinal is enumeration-local, not persistent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ObservedDevice {
    pub enumeration_ordinal: usize,
    pub kind: ObservedDeviceKind,
    pub reported_total_bytes: Option<u64>,
    pub reported_free_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AcceleratorObservation {
    pub schema_version: u16,
    pub source: &'static str,
    pub status: ProbeStatus,
    /// Compile-time paths, not a mapping from device to execution target.
    pub cuda_path_compiled: bool,
    pub metal_path_compiled: bool,
    pub devices: Vec<ObservedDevice>,
    pub serving_qualified: bool,
}

impl AcceleratorObservation {
    /// Explicit opt-in: may initialize the process-wide native backend and
    /// its drivers. Prefer an isolated operator diagnostic process.
    pub fn probe() -> Self {
        #[allow(unused_mut)] // Native GPU features populate the report.
        let mut result = Self {
            schema_version: 1,
            source: "llama_cpp_registered_devices",
            status: ProbeStatus::NativeGpuPathNotCompiled,
            cuda_path_compiled: cfg!(feature = "gguf-cuda"),
            metal_path_compiled: cfg!(all(feature = "gguf-metal", target_os = "macos")),
            devices: Vec::new(),
            serving_qualified: false,
        };
        #[cfg(any(
            feature = "gguf-cuda",
            all(feature = "gguf-metal", target_os = "macos")
        ))]
        native_probe(&mut result);
        result
    }
}

#[cfg(any(
    test,
    feature = "gguf-cuda",
    all(feature = "gguf-metal", target_os = "macos")
))]
fn memory_facts(total: usize, free: usize) -> (Option<u64>, Option<u64>) {
    let total = u64::try_from(total).ok().filter(|value| *value > 0);
    // Zero free is ambiguous in a native report. Never substitute total
    // memory for missing/invalid free memory (or infer physical headroom).
    let free = u64::try_from(free)
        .ok()
        .filter(|value| *value > 0 && total.is_some_and(|t| *value <= t));
    (total, free)
}

#[cfg(any(
    feature = "gguf-cuda",
    all(feature = "gguf-metal", target_os = "macos")
))]
fn native_probe(result: &mut AcceleratorObservation) {
    use llama_cpp_2::{list_llama_ggml_backend_devices, LlamaBackendDeviceType};

    let Ok(backend) = crate::engine::gguf::backend::process_backend() else {
        result.status = ProbeStatus::InitializationFailed;
        return;
    };
    if !backend.supports_gpu_offload() {
        result.status = ProbeStatus::OffloadUnsupported;
        return;
    }
    for (ordinal, device) in list_llama_ggml_backend_devices().into_iter().enumerate() {
        let kind = match device.device_type {
            LlamaBackendDeviceType::Gpu => ObservedDeviceKind::Gpu,
            LlamaBackendDeviceType::IntegratedGpu => ObservedDeviceKind::IntegratedGpu,
            _ => continue,
        };
        if result.devices.len() == MAX_REPORTED_DEVICES {
            result.devices.clear();
            result.status = ProbeStatus::TooManyDevices;
            return;
        }
        let (total, free) = memory_facts(device.memory_total, device.memory_free);
        result.devices.push(ObservedDevice {
            enumeration_ordinal: ordinal,
            kind,
            reported_total_bytes: total,
            reported_free_bytes: free,
        });
    }
    result.status = if result.devices.is_empty() {
        ProbeStatus::NoRegisteredGpu
    } else {
        ProbeStatus::Observed
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_native_memory_is_not_promoted_to_capacity() {
        assert_eq!(memory_facts(0, 0), (None, None));
        assert_eq!(memory_facts(100, 101), (Some(100), None));
        assert_eq!(memory_facts(100, 0), (Some(100), None));
        assert_eq!(memory_facts(100, 80), (Some(100), Some(80)));
    }

    #[cfg(not(any(
        feature = "gguf-cuda",
        all(feature = "gguf-metal", target_os = "macos")
    )))]
    #[test]
    fn non_native_build_reports_unknown_hardware_not_absence() {
        let report = AcceleratorObservation::probe();
        assert_eq!(report.status, ProbeStatus::NativeGpuPathNotCompiled);
        assert!(report.devices.is_empty());
        assert!(!report.serving_qualified);
    }
}
