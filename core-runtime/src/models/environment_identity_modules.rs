//! Loaded native module digests for environment identity: llama.cpp/ggml,
//! ONNX Runtime and CUDA runtime/driver libraries mapped into this process
//! at boot. Windows enumerates with `K32EnumProcessModules` (raw-dylib, no
//! new `windows-sys` feature); Linux parses `/proc/self/maps`. Each file is
//! hashed with the bounded exact-length helper. Only file names and digests
//! are recorded, never directories (which can contain user names).

#![cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::models::integrity::sha256_exact;

/// Never hash more than this per module (a corrupt or hostile mapping).
const MAX_MODULE_BYTES: u64 = 2 << 30;
/// Module stems of interest (a leading `lib` is ignored).
const STEMS: [&str; 7] = [
    "ggml",
    "llama",
    "onnxruntime",
    "cudart",
    "cublas",
    "nvcuda",
    "cuda.",
];

/// One loaded module: file name, length and SHA-256 (`None` when the file
/// could not be read, changed while hashing, or exceeds the bound).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct NativeModule {
    pub file_name: String,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
}

/// Native-library file names this identity covers.
pub(crate) fn of_interest(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_prefix("lib").unwrap_or(&lower);
    let native = lower.ends_with(".dll") || lower.ends_with(".dylib") || lower.contains(".so");
    native && STEMS.iter().any(|prefix| stem.starts_with(prefix))
}

fn digest(path: &Path) -> NativeModule {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let opened = std::fs::File::open(path).ok();
    let bytes = opened
        .as_ref()
        .and_then(|file| file.metadata().ok())
        .map(|meta| meta.len());
    let sha256 = match (opened, bytes) {
        (Some(file), Some(len)) if len <= MAX_MODULE_BYTES => sha256_exact(file, len).ok(),
        _ => None,
    };
    NativeModule {
        file_name,
        bytes,
        sha256,
    }
}

/// Digests of the loaded modules of interest, sorted and de-duplicated.
pub(crate) fn summarize(paths: impl IntoIterator<Item = PathBuf>) -> Vec<NativeModule> {
    let unique: BTreeSet<PathBuf> = paths
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| of_interest(&name.to_string_lossy()))
        })
        .collect();
    let modules: BTreeSet<NativeModule> = unique.iter().map(|path| digest(path)).collect();
    modules.into_iter().collect()
}

/// Mapped file paths from `/proc/self/maps` text (pathname after the
/// fifth field; the earlier fields never contain `/`).
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn maps_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| line.find(" /").map(|at| line[at + 1..].trim_end()))
        .map(PathBuf::from)
        .collect()
}

#[cfg(target_os = "linux")]
pub(super) fn detect() -> (&'static str, Vec<NativeModule>) {
    use std::io::Read;

    let mut text = String::new();
    let read = std::fs::File::open("/proc/self/maps")
        .and_then(|file| file.take(16 << 20).read_to_string(&mut text));
    match read {
        Ok(_) => ("linux-proc-maps", summarize(maps_paths(&text))),
        Err(_) => ("unavailable", Vec::new()),
    }
}

#[cfg(windows)]
pub(super) fn detect() -> (&'static str, Vec<NativeModule>) {
    match windows::loaded_module_paths() {
        Some(paths) => ("windows-psapi", summarize(paths)),
        None => ("unavailable", Vec::new()),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn detect() -> (&'static str, Vec<NativeModule>) {
    ("unsupported", Vec::new())
}

#[cfg(all(windows, not(feature = "cuda")))]
pub(super) use windows::is_system32_module;

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{HANDLE, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    const PATH_UNITS: usize = 32_768;
    const MAX_MODULES: usize = 16_384;

    #[link(name = "kernel32", kind = "raw-dylib")]
    extern "system" {
        fn K32EnumProcessModules(
            process: HANDLE,
            modules: *mut HMODULE,
            bytes: u32,
            needed: *mut u32,
        ) -> i32;
    }

    pub(super) fn module_path(module: HMODULE) -> Option<PathBuf> {
        let mut buffer = vec![0u16; PATH_UNITS];
        // SAFETY: writable buffer of the stated length; a stale handle only
        // makes the call fail (returns 0).
        let len = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), PATH_UNITS as u32) };
        let len = usize::try_from(len).ok()?;
        (len > 0 && len < PATH_UNITS).then(|| OsString::from_wide(&buffer[..len]).into())
    }

    /// Every module handle of this process (grown once if modules appear
    /// between the size query and the copy).
    pub(super) fn loaded_module_paths() -> Option<Vec<PathBuf>> {
        let mut modules: Vec<HMODULE> = vec![std::ptr::null_mut(); 1024];
        for _ in 0..3 {
            let bytes = u32::try_from(modules.len() * std::mem::size_of::<HMODULE>()).ok()?;
            let mut needed = 0u32;
            // SAFETY: pseudo-handle of this process; writable array of
            // `bytes` bytes; `needed` receives the full required size.
            let ok = unsafe {
                K32EnumProcessModules(
                    GetCurrentProcess(),
                    modules.as_mut_ptr(),
                    bytes,
                    &mut needed,
                )
            };
            let count = needed as usize / std::mem::size_of::<HMODULE>();
            if ok == 0 || count > MAX_MODULES {
                return None;
            }
            if count <= modules.len() {
                modules.truncate(count);
                return Some(modules.into_iter().filter_map(module_path).collect());
            }
            modules.resize(count + 64, std::ptr::null_mut());
        }
        None
    }

    /// Whether `module` is `%SystemRoot%\System32\<file>` (case-insensitive).
    #[cfg(not(feature = "cuda"))]
    pub(crate) fn is_system32_module(module: HMODULE, file: &str) -> bool {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

        let mut buffer = vec![0u16; PATH_UNITS];
        // SAFETY: writable buffer of the stated length.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), PATH_UNITS as u32) } as usize;
        if len == 0 || len >= PATH_UNITS {
            return false;
        }
        let expected = PathBuf::from(OsString::from_wide(&buffer[..len])).join(file);
        module_path(module).is_some_and(|actual| {
            actual.to_string_lossy().to_lowercase() == expected.to_string_lossy().to_lowercase()
        })
    }
}
