//! Start-up memory context of the adaptive loop (#137, sidecar of
//! `adaptive_runtime.rs`, Section 4 Razor): the GPU layer count the load
//! path resolves, and what cannot pass a gate from the start.
//!
//! A policy without memory gates resolves nothing and reads nothing. The
//! layer count is resolved only for a `vram` gate; the device is not read
//! here (the first evaluation that needs it reads it, off the async thread).

use crate::models::adaptive_executor::readings::SharedReadings;
use crate::models::adaptive_policy::AdaptiveSelectionPolicy;

/// A gate the operator enabled that no step up can pass as started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartWarning {
    /// `host_memory` is set but host available memory cannot be read.
    HostUnreadable,
    /// `vram` is set but the resolved layer count is unknown or is not the
    /// measured one: every device reading is unknown.
    LayerMismatch,
}

/// The resolved GPU layer count (`None` without a `vram` gate or when
/// `resolve` fails, which holds every VRAM-gated step up) and the start-up
/// warnings. `resolve` is the load path's own resolver.
pub(super) fn memory_context(
    policy: &AdaptiveSelectionPolicy,
    readings: &SharedReadings,
    resolve: impl FnOnce() -> Option<u32>,
) -> (Option<u32>, Vec<StartWarning>) {
    let mut warnings = Vec::new();
    if !policy.memory_gated() {
        return (None, warnings);
    }
    if policy.host_memory.is_some() && readings.host_available().is_none() {
        warnings.push(StartWarning::HostUnreadable);
    }
    let Some(vram) = &policy.vram else {
        return (None, warnings);
    };
    let gpu_layers = resolve();
    if policy.vram_applies(gpu_layers) && gpu_layers != Some(vram.measured_gpu_layers) {
        warnings.push(StartWarning::LayerMismatch);
    }
    (gpu_layers, warnings)
}

/// [`memory_context`] over the daemon's GGUF configuration, each warning
/// logged once.
pub(super) fn at_start(policy: &AdaptiveSelectionPolicy, readings: &SharedReadings) -> Option<u32> {
    let resolve = || {
        let config = crate::config::load_gguf_config().ok()?;
        Some(config.n_gpu_layers)
    };
    let (gpu_layers, warnings) = memory_context(policy, readings, resolve);
    for warning in warnings {
        match warning {
            StartWarning::HostUnreadable => {
                tracing::warn!(target: "gg_core::adaptive", "host_memory gate is enabled but host available memory cannot be read; no step up will pass it");
            }
            StartWarning::LayerMismatch => {
                tracing::warn!(target: "gg_core::adaptive", ?gpu_layers, "vram gate is enabled but the resolved GPU layer count is not the measured one; no step up will pass it");
            }
        }
    }
    gpu_layers
}

#[cfg(test)]
#[path = "adaptive_runtime_memory_tests.rs"]
mod tests;
