//! Regular-file-only open primitive for model hashes and sibling manifests.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::Path;

use crate::engine::error::InferenceError;

/// Open for reading without following the final symlink or reparse point.
/// Reject nonregular files before opening when possible and on the handle
/// before reading. Unix nonblocking open also prevents a substituted FIFO
/// from blocking before its handle can be inspected.
pub fn open_nofollow(path: &Path) -> Result<File, InferenceError> {
    open_nofollow_io(path).map_err(|e| InferenceError::ModelError(e.to_string()))
}

/// Typed custody entrypoint for callers with an existing I/O error contract.
pub(crate) fn open_nofollow_io(path: &Path) -> io::Result<File> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot inspect model file: {e}")))?;
    if !metadata.is_file() && !metadata.file_type().is_symlink() {
        return Err(nonregular());
    }
    open_checked(path)
}

fn open_checked(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path).map_err(|e| open_error(path, e))?;
    #[cfg(windows)]
    refuse_windows_non_disk(&file)?;
    #[cfg(windows)]
    refuse_windows_reparse_point(&file, path)?;
    let metadata = file
        .metadata()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot stat model: {e}")))?;
    if !metadata.is_file() {
        return Err(nonregular());
    }
    Ok(file)
}

fn open_error(path: &Path, e: io::Error) -> io::Error {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::ELOOP) {
        return io::Error::new(
            e.kind(),
            format!(
                "model path is a symbolic link (refused): {}",
                path.display()
            ),
        );
    }
    io::Error::new(e.kind(), format!("cannot open model for hashing: {e}"))
}

fn nonregular() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "model must be a regular file")
}

/// Positively require a disk file on the opened handle. On Windows
/// `Metadata::is_file` only means "not a directory or symlink", so a pipe,
/// console or character device (`NUL`, `CON`, a named pipe) must be refused
/// here, before any metadata query or read can block or succeed on it.
#[cfg(windows)]
fn refuse_windows_non_disk(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
    // SAFETY: the handle is owned by `file`, open and valid for this call.
    let kind = unsafe { GetFileType(file.as_raw_handle() as _) };
    if kind != FILE_TYPE_DISK {
        return Err(nonregular());
    }
    Ok(())
}

/// Fail closed on any reparse point at the opened path (opened, not followed,
/// via `FILE_FLAG_OPEN_REPARSE_POINT`). This includes cloud placeholders,
/// which must be hydrated into regular files before use as model inputs.
#[cfg(windows)]
fn refuse_windows_reparse_point(file: &File, path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let attributes = file
        .metadata()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot stat model: {e}")))?
        .file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "model path is a reparse point such as a symbolic link (refused): {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "integrity_open_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::open_checked;
    use std::path::Path;

    /// The character device `NUL` opens successfully; only the positive
    /// disk-file check on the handle refuses it as nonregular (a metadata
    /// query on a device fails with a different error).
    #[test]
    fn windows_character_device_handle_is_refused_as_nonregular() {
        let err = open_checked(Path::new(r"\\.\NUL")).unwrap_err().to_string();
        assert!(err.contains("regular file"), "{err}");
    }
}
