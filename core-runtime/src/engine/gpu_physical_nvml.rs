//! One NVML memory query from the driver's System32 `nvml.dll`.
//!
//! ggml-cuda loads the same library once while it starts. NVML counts
//! initialisations, so this pair of init and shutdown is independent of it.
//! ggml's fallback to a Program Files copy is deliberately not repeated.

use std::ffi::{c_void, CStr};
use std::mem::{size_of, size_of_val, transmute_copy};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

const NVML: &str = "nvml.dll";

type Plain = unsafe extern "system" fn() -> i32;
type GetCount = unsafe extern "system" fn(*mut u32) -> i32;
type GetHandle = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type GetMemory = unsafe extern "system" fn(*mut c_void, *mut Memory) -> i32;

/// `nvmlMemory_t` (version 1).
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

/// A loaded System32 module, released on drop.
struct Library(HMODULE);

impl Library {
    fn load() -> Option<Self> {
        let name: Vec<u16> = NVML.encode_utf16().chain([0]).collect();
        // SAFETY: NUL-terminated name, no file handle, System32-only search.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        let library = Self(module);
        // A same-named module loaded earlier from elsewhere is refused.
        crate::models::environment_identity::is_system32_module(module, NVML).then_some(library)
    }

    /// # Safety
    /// `F` must be the function pointer type NVML documents for `name`.
    unsafe fn symbol<F: Copy>(&self, name: &CStr) -> Option<F> {
        // SAFETY: live module handle and NUL-terminated symbol name.
        let found = unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }?;
        assert_eq!(size_of::<F>(), size_of_val(&found));
        // SAFETY: same size, and the caller states the documented type.
        Some(unsafe { transmute_copy(&found) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: releases the one reference `load` added.
        unsafe { FreeLibrary(self.0) };
    }
}

/// A successful init, shut down on drop. A failed init is never shut down:
/// that could release another user's NVML reference in this process.
struct Initialised(Plain);

impl Initialised {
    /// # Safety
    /// Both must be NVML's init and shutdown entry points, still loaded.
    unsafe fn begin(init: Plain, shutdown: Plain) -> Option<Self> {
        // SAFETY: documented entry point without arguments.
        if unsafe { init() } != 0 {
            return None;
        }
        Some(Self(shutdown))
    }
}

impl Drop for Initialised {
    fn drop(&mut self) {
        // SAFETY: pairs the successful init in `begin`.
        unsafe { (self.0)() };
    }
}

/// An initialised NVML. [`read`] declares it after the library, so it is
/// dropped, and NVML shut down, before the library is released.
struct Session<'a> {
    library: &'a Library,
    _initialised: Initialised,
}

impl<'a> Session<'a> {
    fn start(library: &'a Library) -> Option<Self> {
        // SAFETY: both are documented as `nvmlReturn_t (void)`.
        let (init, shutdown) = unsafe {
            (
                library.symbol::<Plain>(c"nvmlInit_v2")?,
                library.symbol::<Plain>(c"nvmlShutdown")?,
            )
        };
        // SAFETY: the entry points just resolved, in the borrowed library.
        let initialised = unsafe { Initialised::begin(init, shutdown) }?;
        Some(Self {
            library,
            _initialised: initialised,
        })
    }

    fn memory(&self) -> Option<(u32, u64, u64)> {
        // SAFETY: the types follow the NVML signatures of these names.
        let (count_of, handle_of, memory_of) = unsafe {
            (
                self.library.symbol::<GetCount>(c"nvmlDeviceGetCount_v2")?,
                self.library
                    .symbol::<GetHandle>(c"nvmlDeviceGetHandleByIndex_v2")?,
                self.library
                    .symbol::<GetMemory>(c"nvmlDeviceGetMemoryInfo")?,
            )
        };
        let (mut count, mut device) = (0u32, std::ptr::null_mut());
        let mut memory = Memory::default();
        // SAFETY: NVML is initialised; each call writes only its own output,
        // and the handle is used only after the call that sets it succeeded.
        let ok = unsafe {
            count_of(&mut count) == 0
                && handle_of(0, &mut device) == 0
                && memory_of(device, &mut memory) == 0
        };
        ok.then_some((count, memory.free, memory.total))
    }
}

/// `(device count, free, total)` of NVML device 0; `None` on any failure.
pub(super) fn read() -> Option<(u32, u64, u64)> {
    let library = Library::load()?;
    let session = Session::start(&library)?;
    session.memory()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SHUTDOWNS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn succeeds() -> i32 {
        0
    }
    unsafe extern "system" fn fails() -> i32 {
        1
    }
    unsafe extern "system" fn counts() -> i32 {
        SHUTDOWNS.fetch_add(1, Ordering::SeqCst);
        0
    }

    #[test]
    fn only_a_successful_init_is_shut_down() {
        // SAFETY: local functions of the documented type.
        assert!(unsafe { Initialised::begin(fails, counts) }.is_none());
        assert_eq!(SHUTDOWNS.load(Ordering::SeqCst), 0);
        // SAFETY: as above.
        drop(unsafe { Initialised::begin(succeeds, counts) });
        assert_eq!(SHUTDOWNS.load(Ordering::SeqCst), 1);
    }
}
