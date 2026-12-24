//! Accelerator facts for environment identity (sidecar of
//! `environment_identity.rs`): the CUDA driver API version and the digests
//! of loaded native inference/accelerator modules.
//!
//! Driver version, without initializing a driver at boot:
//! * with the `cuda` feature, through GG-CORE's cached fail-closed driver
//!   probe (`engine/cuda_driver.rs`), then `cuDriverGetVersion`, which the
//!   driver API allows before `cuInit` and which creates no context;
//! * otherwise only when the driver library is *already* loaded (a
//!   `gguf-cuda` build links it): `GetModuleHandleW` (verified to be the
//!   System32 `nvcuda.dll`) or `dlopen(RTLD_NOLOAD)`, which never load it.
//!   A driver that is not loaded is recorded as `not-loaded`.

use serde::Serialize;

#[path = "environment_identity_modules.rs"]
pub(super) mod modules;

pub use modules::NativeModule;

/// Accelerator runtime facts measured at boot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AcceleratorFacts {
    /// `<major>.<minor>`, or `absent`, `refused`, `not-loaded`,
    /// `unavailable` or `unsupported-os`.
    pub cuda_driver: String,
    /// How loaded modules were enumerated (`windows-psapi`,
    /// `linux-proc-maps`, `unsupported`, `unavailable`).
    pub native_modules_probe: &'static str,
    /// Loaded modules of interest, sorted; file names only, never paths.
    pub native_modules: Vec<NativeModule>,
}

impl AcceleratorFacts {
    /// Boot-time probe (see the module documentation).
    pub fn detect() -> Self {
        // Driver first: a probe that pins the driver library must be
        // reflected in the module list of the same (and every later) call.
        let cuda_driver = cuda_driver();
        let (native_modules_probe, native_modules) = modules::detect();
        Self {
            cuda_driver,
            native_modules_probe,
            native_modules,
        }
    }
}

/// `12090` -> `12.9`, `13000` -> `13.0` (CUDA's `1000 * major + 10 * minor`).
/// Compiled only where a driver probe (or the unit test) calls it; macOS
/// without the `cuda` feature has none.
#[cfg(any(feature = "cuda", windows, target_os = "linux", test))]
pub(super) fn format_driver_version(version: i32) -> String {
    format!("{}.{}", version / 1000, (version % 1000) / 10)
}

#[cfg(feature = "cuda")]
fn cuda_driver() -> String {
    use crate::engine::CudaError;
    match crate::engine::cuda::driver::driver_version() {
        Ok(version) => format_driver_version(version),
        Err(CudaError::DriverNotFound) => "absent".into(),
        Err(CudaError::UntrustedDriver(_)) => "refused".into(),
        Err(_) => "unavailable".into(),
    }
}

#[cfg(all(not(feature = "cuda"), windows))]
fn cuda_driver() -> String {
    loaded::windows_driver_version()
}

#[cfg(all(not(feature = "cuda"), target_os = "linux"))]
fn cuda_driver() -> String {
    loaded::linux_driver_version()
}

#[cfg(all(not(feature = "cuda"), not(any(windows, target_os = "linux"))))]
fn cuda_driver() -> String {
    "unsupported-os".into()
}

/// `cuDriverGetVersion` through an already-loaded driver library only.
#[cfg(all(not(feature = "cuda"), any(windows, target_os = "linux")))]
mod loaded {
    /// CUDA's `CUresult cuDriverGetVersion(int*)` (`CUDAAPI` = stdcall on
    /// 32-bit Windows, which `extern "system"` matches everywhere).
    type GetVersion = unsafe extern "system" fn(*mut i32) -> i32;

    fn call(get_version: GetVersion) -> String {
        let mut version = 0i32;
        // SAFETY: a `cuDriverGetVersion` entry point of a loaded driver; it
        // only writes one integer.
        let status = unsafe { get_version(&mut version) };
        if status == 0 && version > 0 {
            super::format_driver_version(version)
        } else {
            "unavailable".into()
        }
    }

    #[cfg(windows)]
    pub(super) fn windows_driver_version() -> String {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

        let name: Vec<u16> = "nvcuda.dll\0".encode_utf16().collect();
        // SAFETY: NUL-terminated name; GetModuleHandleW never loads a module.
        let module = unsafe { GetModuleHandleW(name.as_ptr()) };
        if module.is_null() {
            return "not-loaded".into();
        }
        if !super::modules::is_system32_module(module, "nvcuda.dll") {
            return "refused".into();
        }
        // SAFETY: live module handle, NUL-terminated ASCII symbol name.
        let symbol = unsafe { GetProcAddress(module, c"cuDriverGetVersion".as_ptr().cast()) };
        type Exported = unsafe extern "system" fn() -> isize;
        // SAFETY: the exported symbol has the documented `GetVersion` ABI.
        symbol.map_or("unavailable".into(), |f| {
            call(unsafe { std::mem::transmute::<Exported, GetVersion>(f) })
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn linux_driver_version() -> String {
        // SAFETY: RTLD_NOLOAD only returns a handle to an already-loaded
        // library (adding one reference, released below); nothing is loaded.
        let handle = unsafe {
            libc::dlopen(
                c"libcuda.so.1".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_NOLOAD,
            )
        };
        if handle.is_null() {
            return "not-loaded".into();
        }
        // SAFETY: live handle and NUL-terminated symbol name.
        let symbol = unsafe { libc::dlsym(handle, c"cuDriverGetVersion".as_ptr()) };
        let version = if symbol.is_null() {
            "unavailable".into()
        } else {
            // SAFETY: the exported symbol has the documented `GetVersion` ABI.
            call(unsafe { std::mem::transmute::<*mut libc::c_void, GetVersion>(symbol) })
        };
        // SAFETY: releases only the reference RTLD_NOLOAD added.
        unsafe { libc::dlclose(handle) };
        version
    }
}
