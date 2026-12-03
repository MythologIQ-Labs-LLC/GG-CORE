//! Fail-closed CUDA driver discovery, run before every GG-CORE cudarc entry point.
//!
//! cudarc's `dynamic-loading` loader panics when no driver library exists. On
//! Windows it also probes `cuda*.dll` names through the default DLL search
//! order (application directory, current directory, system directories and
//! `PATH`) before it tries `nvcuda.dll`, so a planted `cuda.dll` could run code
//! inside the runtime. [`ensure_driver`] probes once per process, caches the
//! verdict, and every later caller receives the cached error instead of a
//! panic or a second, possibly hijacked, library search.
//!
//! Residual risk (documented, not hidden): the Windows check samples the DLL
//! search path once; a file planted between that sample and cudarc's own load
//! is outside this guard, as is a process-wide `SetDllDirectory` change made
//! by an embedding host. Linux keeps the platform loader's standard search
//! (`ld.so` cache, `LD_LIBRARY_PATH`), which an operator controls.

use std::sync::OnceLock;

use super::CudaError;

#[cfg(windows)]
#[path = "cuda_driver_windows.rs"]
mod windows;

/// Why the driver cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DriverProbe {
    /// No driver library is installed (normal on CPU-only hosts).
    Absent,
    /// A library exists but GG-CORE refuses to let cudarc load it.
    Refused(String),
}

static DRIVER: OnceLock<Result<(), DriverProbe>> = OnceLock::new();

/// Probe the CUDA driver once; later calls return the cached verdict.
pub(crate) fn ensure_driver() -> Result<(), CudaError> {
    DRIVER.get_or_init(probe).clone().map_err(probe_error)
}

/// Map a cached probe verdict to the public error type.
pub(crate) fn probe_error(probe: DriverProbe) -> CudaError {
    match probe {
        DriverProbe::Absent => CudaError::DriverNotFound,
        DriverProbe::Refused(reason) => CudaError::UntrustedDriver(reason),
    }
}

#[cfg(windows)]
fn probe() -> Result<(), DriverProbe> {
    // Pins System32\nvcuda.dll in the process and refuses shadowing names,
    // so cudarc's later plain-name load binds to the already-loaded module.
    windows::pin_system_driver()
}

#[cfg(not(windows))]
fn probe() -> Result<(), DriverProbe> {
    // SAFETY: loads and releases the operator-installed driver library by
    // cudarc's own candidate names; no driver entry point is called here.
    if unsafe { cudarc::driver::sys::is_culib_present() } {
        Ok(())
    } else {
        Err(DriverProbe::Absent)
    }
}

/// CUDA driver API version (`cuDriverGetVersion`, e.g. 12090 for 12.9),
/// after the fail-closed probe. The driver API documents this call as valid
/// before `cuInit`: it neither initializes the driver nor creates a context,
/// so environment identity may call it at boot.
pub(crate) fn driver_version() -> Result<i32, CudaError> {
    ensure_driver()?;
    let mut version: std::ffi::c_int = 0;
    // SAFETY: the probe above verified (on Windows: pinned) the driver
    // library cudarc resolves; the call only writes one integer.
    let status = unsafe { cudarc::driver::sys::cuDriverGetVersion(&mut version) };
    if status != cudarc::driver::sys::CUresult::CUDA_SUCCESS || version <= 0 {
        return Err(CudaError::DriverNotFound);
    }
    Ok(version)
}

/// Number of CUDA devices, after the fail-closed driver probe.
pub(crate) fn device_count() -> Result<usize, CudaError> {
    ensure_driver()?;
    let count = super::CudaDevice::device_count().map_err(|_| CudaError::DriverNotFound)?;
    if count <= 0 {
        return Err(CudaError::NoDevicesDetected);
    }
    usize::try_from(count).map_err(|_| CudaError::NoDevicesDetected)
}

/// Open the primary context of one device, after the driver probe.
pub(crate) fn open_device(index: usize) -> Result<std::sync::Arc<super::CudaDevice>, CudaError> {
    ensure_driver()?;
    super::CudaDevice::new(index).map_err(|e| CudaError::DeviceNotFound {
        index,
        reason: format!("failed to initialize device: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_verdicts_map_to_fail_closed_errors() {
        assert!(matches!(
            probe_error(DriverProbe::Absent),
            CudaError::DriverNotFound
        ));
        match probe_error(DriverProbe::Refused("cuda.dll on PATH".into())) {
            CudaError::UntrustedDriver(reason) => assert!(reason.contains("cuda.dll")),
            other => panic!("wrong error: {other:?}"),
        }
    }

    #[test]
    fn repeated_probes_return_one_cached_verdict() {
        // Never panics on a host without a driver, and never re-probes.
        let first = ensure_driver().is_ok();
        for _ in 0..3 {
            assert_eq!(ensure_driver().is_ok(), first);
        }
    }
}
