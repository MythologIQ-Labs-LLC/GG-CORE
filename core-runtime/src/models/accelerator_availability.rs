//! Boot-time accelerator availability for the advisory hardware profile
//! (owner decision OD-11).
//!
//! A process-global cache answers "is a CUDA device registered with
//! llama.cpp in this daemon?". The probe runs at most once, at daemon boot,
//! only when GPU offload is configured, before the environment identity is
//! recorded (and, on Linux, before the syscall filter). It never runs on a
//! request. Unwarmed processes, including every in-process Rust/FFI/Python
//! caller, builds without the compiled CUDA path and CPU-configured daemons,
//! read `unknown`.
//!
//! The device registry is not read after boot, except by the adaptive VRAM
//! gate, when the operator enabled it and offload is configured: that gate
//! reads one device's free memory per evaluation through
//! `engine::gpu_admission::device_headroom` (#137). It never updates this
//! cache, and a CPU-configured daemon never takes that path.
//!
//! This is presence evidence only: not a placement receipt, an admission
//! budget or a serving qualification. Model loading keeps its own fail-closed
//! device checks (`engine/gguf/offload_devices.rs`); nothing here authorizes
//! or falls back to CPU execution.

use std::sync::OnceLock;

use super::hardware_profile::TargetAvailability;

/// Cached availability per accelerator target. Metal is never probed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceleratorAvailability {
    pub cuda: TargetAvailability,
    pub metal: TargetAvailability,
}

const UNKNOWN: AcceleratorAvailability = AcceleratorAvailability {
    cuda: TargetAvailability::Unknown,
    metal: TargetAvailability::Unknown,
};

static CACHE: OnceLock<AcceleratorAvailability> = OnceLock::new();

/// Read the cache; never probes. Unknown for both targets when unwarmed.
pub fn cached() -> AcceleratorAvailability {
    CACHE.get().copied().unwrap_or(UNKNOWN)
}

/// Daemon boot only; in-process callers unsupported, values stay Unknown
/// for them. Initializes the process-wide native backend and its drivers at
/// most once. A no-op without the compiled CUDA path.
#[doc(hidden)]
pub fn warm_accelerator_availability() {
    #[cfg(feature = "gguf-cuda")]
    let _ = CACHE.get_or_init(probe);
}

#[cfg(feature = "gguf-cuda")]
fn probe() -> AcceleratorAvailability {
    use super::accelerator_observation::{AcceleratorObservation, ProbeStatus};

    let status = AcceleratorObservation::probe().status;
    let devices = if status == ProbeStatus::Observed {
        llama_cpp_2::list_llama_ggml_backend_devices()
    } else {
        Vec::new()
    };
    AcceleratorAvailability {
        cuda: classify(status, &devices),
        metal: TargetAvailability::Unknown,
    }
}

/// Pure mapping from a probe status and the raw registered devices (backend
/// name, total, free, index) to CUDA availability. Exhausted capacity is
/// still a present device; a duplicate index or an inconsistent reading on
/// any identity-eligible CUDA device is not evidence either way.
#[cfg(all(feature = "gguf", any(test, feature = "gguf-cuda")))]
pub(crate) fn classify(
    status: super::accelerator_observation::ProbeStatus,
    devices: &[llama_cpp_2::LlamaBackendDevice],
) -> TargetAvailability {
    use super::accelerator_observation::ProbeStatus;
    use crate::engine::gguf::device_eligibility::eligible;

    match status {
        ProbeStatus::NoRegisteredGpu | ProbeStatus::OffloadUnsupported => {
            return TargetAvailability::VerifiedUnavailable;
        }
        ProbeStatus::NativeGpuPathNotCompiled
        | ProbeStatus::InitializationFailed
        | ProbeStatus::TooManyDevices => return TargetAvailability::Unknown,
        ProbeStatus::Observed => {}
    }
    let cuda: Vec<_> = devices
        .iter()
        .filter(|d| eligible(d, true, false))
        .collect();
    let duplicate = (1..cuda.len()).any(|i| cuda[..i].iter().any(|d| d.index == cuda[i].index));
    let inconsistent = cuda
        .iter()
        .any(|d| d.memory_total == 0 || d.memory_free > d.memory_total);
    if duplicate || inconsistent {
        TargetAvailability::Unknown
    } else if cuda.is_empty() {
        TargetAvailability::VerifiedUnavailable
    } else {
        TargetAvailability::VerifiedAvailable
    }
}

#[cfg(test)]
#[path = "accelerator_availability_tests.rs"]
mod tests;
