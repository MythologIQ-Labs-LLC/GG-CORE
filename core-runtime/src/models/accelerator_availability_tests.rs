//! Model-free and GPU-free. No test here (or anywhere in the lib unit
//! tests) may call `warm_accelerator_availability`: the cache is
//! process-global and other tests pin the unwarmed `unknown` values.

use super::*;

#[test]
fn unwarmed_cache_reports_unknown_for_both_targets() {
    assert_eq!(cached(), UNKNOWN);
    assert_eq!(cached().cuda, TargetAvailability::Unknown);
    assert_eq!(cached().metal, TargetAvailability::Unknown);
}

#[cfg(feature = "gguf")]
mod classify_table {
    use llama_cpp_2::{LlamaBackendDevice, LlamaBackendDeviceType};

    use super::super::classify;
    use crate::models::accelerator_observation::ProbeStatus;
    use crate::models::hardware_profile::TargetAvailability::{
        self, Unknown, VerifiedAvailable, VerifiedUnavailable,
    };
    use LlamaBackendDeviceType::{Cpu, Gpu, IntegratedGpu};

    fn device(
        index: usize,
        backend: &str,
        kind: LlamaBackendDeviceType,
        total: usize,
        free: usize,
    ) -> LlamaBackendDevice {
        LlamaBackendDevice {
            index,
            name: format!("device{index}"),
            description: String::new(),
            backend: backend.into(),
            memory_total: total,
            memory_free: free,
            device_type: kind,
        }
    }

    #[test]
    fn non_observed_statuses_ignore_the_device_list() {
        let sane = [device(0, "CUDA", Gpu, 1024, 512)];
        for (status, expected) in [
            (ProbeStatus::NoRegisteredGpu, VerifiedUnavailable),
            (ProbeStatus::OffloadUnsupported, VerifiedUnavailable),
            (ProbeStatus::NativeGpuPathNotCompiled, Unknown),
            (ProbeStatus::InitializationFailed, Unknown),
            (ProbeStatus::TooManyDevices, Unknown),
        ] {
            assert_eq!(classify(status, &sane), expected, "{status:?}");
            assert_eq!(classify(status, &[]), expected, "{status:?} empty");
        }
    }

    fn observed(devices: &[LlamaBackendDevice]) -> TargetAvailability {
        classify(ProbeStatus::Observed, devices)
    }

    #[test]
    fn observed_cuda_devices_with_sane_readings_are_available() {
        assert_eq!(
            observed(&[device(0, "CUDA", Gpu, 1024, 512)]),
            VerifiedAvailable
        );
        assert_eq!(
            observed(&[device(0, "cuda", IntegratedGpu, 8, 8)]),
            VerifiedAvailable
        );
        // Exhausted capacity never downgrades presence.
        assert_eq!(
            observed(&[device(0, "CUDA", Gpu, 1024, 0)]),
            VerifiedAvailable
        );
        let mixed = [
            device(0, "CPU", Cpu, 0, 0),
            device(1, "MTL", Gpu, 0, 9),
            device(2, "CUDA", Gpu, 1024, 512),
            device(3, "CUDA", Gpu, 2048, 0),
        ];
        assert_eq!(observed(&mixed), VerifiedAvailable);
    }

    #[test]
    fn inconsistent_readings_or_duplicate_indices_are_unknown() {
        assert_eq!(observed(&[device(0, "CUDA", Gpu, 0, 0)]), Unknown);
        assert_eq!(observed(&[device(0, "CUDA", Gpu, 100, 101)]), Unknown);
        let duplicate = [
            device(4, "CUDA", Gpu, 1024, 512),
            device(4, "CUDA", Gpu, 1024, 512),
        ];
        assert_eq!(observed(&duplicate), Unknown);
        // One bad eligible device taints an otherwise sane report.
        let tainted = [
            device(0, "CUDA", Gpu, 1024, 512),
            device(1, "CUDA", Gpu, 0, 0),
        ];
        assert_eq!(observed(&tainted), Unknown);
    }

    #[test]
    fn observed_without_an_eligible_cuda_device_is_unavailable() {
        assert_eq!(observed(&[]), VerifiedUnavailable);
        assert_eq!(
            observed(&[device(0, "MTL", Gpu, 1024, 512)]),
            VerifiedUnavailable
        );
        assert_eq!(
            observed(&[device(0, "Vulkan", Gpu, 1024, 512)]),
            VerifiedUnavailable
        );
        let non_gpu = [
            device(0, "CPU", Cpu, 1024, 512),
            device(1, "CUDA", Cpu, 1024, 512),
        ];
        assert_eq!(observed(&non_gpu), VerifiedUnavailable);
        // Ineligible devices never taint: their indices and readings are ignored.
        let ignored = [device(7, "MTL", Gpu, 0, 9), device(7, "CPU", Cpu, 0, 9)];
        assert_eq!(observed(&ignored), VerifiedUnavailable);
    }
}
