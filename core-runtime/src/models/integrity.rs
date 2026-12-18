//! Model file integrity: manifest hash verification and load-time identity.
//!
//! The file is hashed through a handle opened without following a final
//! symlink (Unix `O_NOFOLLOW`), and the handle's identity is captured so the
//! dispatcher can confirm, after the backend has loaded the model by path,
//! that the path still names the same file object (volume + file index, or
//! device + inode) that was hashed. A path whose object differs at that point
//! fails the load. This is path-identity evidence only: it does NOT prove which
//! bytes the backend actually read. The backend reopens by path, so a swap and
//! swap-back while the backend is reading, an in-place rewrite, a hardlink
//! alias or a parent-directory reparse race is outside this check; all of
//! them require write access to the models directory.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::engine::error::InferenceError;
use crate::models::manifest::ModelManifest;
use crate::telemetry::{log_security_event, SecurityEvent};

#[path = "integrity_open.rs"]
mod open;
pub use open::open_nofollow;
pub(crate) use open::open_nofollow_io;

#[path = "integrity_bounded.rs"]
mod bounded;
#[cfg(test)]
pub(crate) use bounded::tests::Scripted;
pub(crate) use bounded::{sha256_exact, SizedRead, StreamFault};

/// Identity of the file that was hashed: device + inode on Unix; volume
/// serial + NTFS file index on Windows (the handle-level identity that
/// survives renames and differs between distinct files). Size on both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIdentity {
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume: u32,
    #[cfg(windows)]
    index: u64,
}

impl FileIdentity {
    /// Size of the file when its identity was captured.
    pub fn size_bytes(&self) -> u64 {
        self.len
    }

    /// Identity of an open handle.
    fn of_open(file: &File) -> Result<Self, InferenceError> {
        let md = file
            .metadata()
            .map_err(|e| InferenceError::ModelError(format!("cannot stat model: {}", e)))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                len: md.len(),
                dev: md.dev(),
                ino: md.ino(),
            })
        }
        #[cfg(windows)]
        {
            let (volume, index) = windows_file_id(file)?;
            Ok(Self {
                len: md.len(),
                volume,
                index,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self { len: md.len() })
        }
    }

    /// Identity of whatever `path` names now. Unix: `lstat` semantics, so a
    /// nonregular entry is refused. Windows: reopen without following final
    /// reparse points, even if a link would name the same file.
    fn at_path(path: &Path) -> Result<Self, InferenceError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let md = std::fs::symlink_metadata(path)
                .map_err(|e| InferenceError::ModelError(format!("cannot re-stat model: {}", e)))?;
            if !md.is_file() {
                return Err(InferenceError::ModelError(
                    "model must be a regular file".into(),
                ));
            }
            Ok(Self {
                len: md.len(),
                dev: md.dev(),
                ino: md.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let file = open_nofollow(path)?;
            Self::of_open(&file)
        }
    }
}

/// Volume serial number + 64-bit file index of an open handle.
#[cfg(windows)]
fn windows_file_id(file: &File) -> Result<(u32, u64), InferenceError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: `file` is an open, valid handle for the duration of the call and
    // a zeroed BY_HANDLE_FILE_INFORMATION is a valid out-parameter.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
    if ok == 0 {
        return Err(InferenceError::ModelError(
            "cannot query model file identity".into(),
        ));
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index))
}

/// Streaming SHA-256 of the file plus the identity of the handle hashed.
pub fn hash_file(path: &Path) -> Result<(String, FileIdentity), InferenceError> {
    let mut file = open_nofollow(path)?;
    let identity = FileIdentity::of_open(&file)?;
    let size = identity.size_bytes();
    let digest = crate::telemetry::load_phase::timed_bytes("custody_hash", size, || {
        digest_stream(&mut file)
    })?;
    Ok((digest, identity))
}

/// Lowercase hex SHA-256 of everything `file` yields. One MiB reads keep
/// syscall overhead negligible against storage and SHA-256 throughput.
fn digest_stream(file: &mut std::fs::File) -> Result<String, InferenceError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| InferenceError::ModelError(format!("hashing read failed: {}", e)))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Regular-file custody without a digest, for the manifest-free GGUF path:
/// the same no-follow, nonblocking, regular-file (Windows: disk handle, no
/// reparse point) open as hashing, returning the opened file's identity for
/// the post-load re-check. Nothing is read.
pub fn custody_identity(path: &Path) -> Result<FileIdentity, InferenceError> {
    let file = open_nofollow(path)?;
    FileIdentity::of_open(&file)
}

/// Streaming SHA-256 hex digest of the file at `path`.
pub fn file_sha256_hex(path: &Path) -> Result<String, InferenceError> {
    hash_file(path).map(|(hex, _)| hex)
}

/// Verify the file's digest against the manifest's declared `sha256`.
/// Returns the identity of the hashed file for a post-load re-check.
pub fn verify_manifest_hash(
    model_path: &Path,
    manifest: &ModelManifest,
) -> Result<FileIdentity, InferenceError> {
    let (actual, identity) = hash_file(model_path)?;
    // A pinned manifest attests both digest and declared on-disk length.
    // Matching the hash alone must not mark contradictory metadata valid:
    // consumers may rely on size_bytes for pre-admission and capacity plans.
    if identity.len != manifest.size_bytes {
        return Err(size_mismatch(model_path, manifest, identity.len));
    }
    if !actual.eq_ignore_ascii_case(&manifest.sha256) {
        log_security_event(
            SecurityEvent::ModelHashMismatch,
            "model file hash does not match its manifest",
            &[
                ("model_id", &manifest.model_id),
                ("path", &model_path.display().to_string()),
                ("declared", &manifest.sha256),
                ("actual", &actual),
            ],
        );
        return Err(InferenceError::ModelError(format!(
            "model hash mismatch for '{}': manifest declares sha256 {} but the file hashes to {}",
            manifest.model_id, manifest.sha256, actual
        )));
    }
    Ok(identity)
}

fn size_mismatch(model_path: &Path, manifest: &ModelManifest, actual: u64) -> InferenceError {
    log_security_event(
        SecurityEvent::ModelHashMismatch,
        "model file size does not match its manifest",
        &[
            ("model_id", &manifest.model_id),
            ("path", &model_path.display().to_string()),
            ("declared_bytes", &manifest.size_bytes.to_string()),
            ("actual_bytes", &actual.to_string()),
        ],
    );
    InferenceError::ModelError(format!(
        "model size mismatch for '{}': manifest declares {} bytes but file has {}",
        manifest.model_id, manifest.size_bytes, actual
    ))
}

/// Confirm that `path` still names the file object whose identity was
/// captured at hash time. `lstat` semantics: a symlink swapped in never
/// matches a regular file's identity. A match is path-identity evidence, not
/// proof of the bytes the backend loaded (see the module documentation).
pub fn check_identity_unchanged(path: &Path, hashed: &FileIdentity) -> Result<(), InferenceError> {
    let now = FileIdentity::at_path(path);
    if matches!(&now, Ok(identity) if identity == hashed) {
        return Ok(());
    }
    log_security_event(
        SecurityEvent::ModelHashMismatch,
        "model file identity could not be confirmed after hash verification and load",
        &[("path", &path.display().to_string())],
    );
    match now {
        Err(error) => Err(error),
        Ok(_) => Err(InferenceError::ModelError(format!(
            "model file changed during load (path no longer names the hashed file): {}",
            path.display()
        ))),
    }
}

#[cfg(test)]
#[path = "integrity_tests.rs"]
mod tests;
