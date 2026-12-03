//! Windows CUDA driver pinning (review of #318).
//!
//! cudarc tries `cuda.dll`, `cuda64.dll`, `cuda64_12.dll`, ... before
//! `nvcuda.dll`, each through the default DLL search order. Pre-loading the
//! real driver alone would not stop a planted `cuda*.dll` (a different module
//! name), so this module:
//! 1. refuses when any cudarc `cuda*` candidate name resolves anywhere on the
//!    DLL search path (located with `SearchPathW`, which maps nothing and runs
//!    no code);
//! 2. loads `nvcuda.dll` with `LOAD_LIBRARY_SEARCH_SYSTEM32` (System32 only)
//!    and keeps it loaded for the process lifetime, so cudarc's later
//!    plain-name load binds to that module;
//! 3. verifies the loaded module's file is `%SystemRoot%\System32\nvcuda.dll`
//!    (an earlier load from another directory is refused).
//!
//! The direct `windows-sys` calls are used instead of
//! `libloading::os::windows::Library::load_with_flags` because `libloading`
//! is not a direct dependency; adding it would change the lock file.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::Storage::FileSystem::SearchPathW;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

use super::DriverProbe;

const DRIVER: &str = "nvcuda.dll";
/// Long-path capacity (UTF-16 units) for every path query.
const PATH_UNITS: usize = 32_768;

/// Pin the System32 NVIDIA driver before any cudarc call.
pub(super) fn pin_system_driver() -> Result<(), DriverProbe> {
    refuse_shadowing_candidates()?;
    let expected = system_directory()?.join(DRIVER);
    let actual = module_path(load_from_system32()?)?;
    if !same_file_name(&actual, &expected) {
        return Err(DriverProbe::Refused(format!(
            "{DRIVER} is loaded from {} instead of {}",
            actual.display(),
            expected.display()
        )));
    }
    Ok(())
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide(buffer: &[u16], len: u32) -> Option<PathBuf> {
    let len = usize::try_from(len).ok()?;
    (len > 0 && len < buffer.len()).then(|| OsString::from_wide(&buffer[..len]).into())
}

/// Refuse when a name cudarc probes before `nvcuda.dll` exists on the path.
fn refuse_shadowing_candidates() -> Result<(), DriverProbe> {
    let mut buffer = vec![0u16; PATH_UNITS];
    for name in cudarc::get_lib_name_candidates("cuda") {
        let file = wide(OsStr::new(&name));
        // SAFETY: NUL-terminated input, writable buffer of the stated length;
        // SearchPathW only locates the file (nothing is mapped or executed).
        let len = unsafe {
            SearchPathW(
                std::ptr::null(),
                file.as_ptr(),
                std::ptr::null(),
                PATH_UNITS as u32,
                buffer.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if len > 0 {
            let found = from_wide(&buffer, len).unwrap_or_else(|| PathBuf::from(&name));
            return Err(DriverProbe::Refused(format!(
                "{name} resolves on the DLL search path ({}); cudarc would load it before \
                 System32\\{DRIVER}",
                found.display()
            )));
        }
    }
    Ok(())
}

fn system_directory() -> Result<PathBuf, DriverProbe> {
    let mut buffer = vec![0u16; PATH_UNITS];
    // SAFETY: writable buffer of the stated length.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), PATH_UNITS as u32) };
    from_wide(&buffer, len)
        .ok_or_else(|| DriverProbe::Refused("system directory is unavailable".into()))
}

/// Load (or find the already-loaded) `nvcuda.dll`, searching System32 only.
/// The handle is intentionally never freed: it pins the module for cudarc.
fn load_from_system32() -> Result<HMODULE, DriverProbe> {
    let name = wide(OsStr::new(DRIVER));
    // SAFETY: NUL-terminated module name, no file handle, System32-only search.
    let module = unsafe {
        LoadLibraryExW(
            name.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(DriverProbe::Absent);
    }
    Ok(module)
}

fn module_path(module: HMODULE) -> Result<PathBuf, DriverProbe> {
    let mut buffer = vec![0u16; PATH_UNITS];
    // SAFETY: live module handle (never freed) and a writable buffer.
    let len = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), PATH_UNITS as u32) };
    from_wide(&buffer, len)
        .ok_or_else(|| DriverProbe::Refused(format!("cannot resolve the loaded {DRIVER} path")))
}

/// Windows paths compare case-insensitively.
fn same_file_name(left: &std::path::Path, right: &std::path::Path) -> bool {
    let fold = |p: &std::path::Path| p.to_string_lossy().to_lowercase();
    fold(left) == fold(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_comparison_is_case_insensitive_and_exact() {
        let system = PathBuf::from(r"C:\Windows\System32\nvcuda.dll");
        assert!(same_file_name(
            &system,
            &PathBuf::from(r"c:\WINDOWS\system32\NVCUDA.DLL")
        ));
        assert!(!same_file_name(
            &system,
            &PathBuf::from(r"C:\tools\nvcuda.dll")
        ));
    }

    #[test]
    fn wide_buffers_reject_empty_and_truncated_results() {
        let buffer = [b'a' as u16, b'b' as u16, 0];
        assert_eq!(from_wide(&buffer, 2), Some(PathBuf::from("ab")));
        assert_eq!(from_wide(&buffer, 0), None);
        assert_eq!(from_wide(&buffer, 3), None);
    }

    #[test]
    fn cudarc_probes_shadowing_names_before_the_driver() {
        // The defect this module closes: `cuda*.dll` names precede nvcuda.dll.
        let names = cudarc::get_lib_name_candidates("cuda");
        assert_eq!(names.first().map(String::as_str), Some("cuda.dll"));
        assert!(names.iter().all(|n| !n.eq_ignore_ascii_case(DRIVER)));
    }
}
