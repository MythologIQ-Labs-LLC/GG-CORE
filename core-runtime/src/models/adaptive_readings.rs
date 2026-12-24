//! Memory readings seam for the adaptive executor (#137). The production
//! source reads the host and the one offload device on every call, caches
//! nothing and acts on nothing; tests inject a counting fake.
//!
//! Readings are advisory, point-in-time and may be wrong by the time a
//! switch loads. `None` is unknown, and an enabled gate never steps up on
//! unknown. The executor calls a method only for a gate the operator
//! enabled, and `device_free` only when offload is configured.

use std::sync::Arc;

/// One reading per call; `None` when the value is unknown.
pub(crate) trait MemoryReadings {
    /// Physical memory the host reports as available, in bytes.
    fn host_available(&self) -> Option<u64>;
    /// Free memory of the one offload device less its driver reserve, in
    /// bytes. May touch the native device registry; never blocks.
    fn device_free(&self) -> Option<u64>;
}

pub(crate) type SharedReadings = Arc<dyn MemoryReadings + Send + Sync>;

/// The daemon's own host: `memory::host` and `engine::gpu_admission`.
pub(crate) struct HostReadings;

impl MemoryReadings for HostReadings {
    fn host_available(&self) -> Option<u64> {
        crate::memory::host::available_physical_bytes()
    }

    /// Windows only for now: the Linux syscall filter has not been
    /// qualified for a device query, so every other platform reads unknown.
    fn device_free(&self) -> Option<u64> {
        if cfg!(windows) {
            crate::engine::gpu_admission::device_headroom()
        } else {
            None
        }
    }
}

/// The production readings source.
pub(crate) fn host_readings() -> SharedReadings {
    Arc::new(HostReadings)
}

#[cfg(test)]
#[path = "adaptive_readings_tests.rs"]
mod tests;
