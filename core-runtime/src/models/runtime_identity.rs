//! Runtime identity: SHA-256 of the running executable file (#50).
//!
//! Computed once per process and cached. The daemon computes it at boot,
//! before the syscall filter is installed (resolving the executable path
//! needs `readlink`, which the Linux seccomp allowlist does not permit);
//! request handlers only read the cache and never compute it.
//!
//! The executable is opened with the shared no-follow, regular-file custody
//! open and hashed with the exact-length bounded helper, so a symlinked,
//! nonregular, growing or truncating file yields `None`, never a digest.
//! This identifies the file at the executable path when it was hashed; it is
//! not proof of the image the process mapped, nor environment identity.

use std::path::Path;
use std::sync::OnceLock;

use super::integrity::{open_nofollow, sha256_exact, SizedRead};

static RUNTIME_SHA256: OnceLock<Option<String>> = OnceLock::new();

/// The executable's digest, computing and caching it on first call. Call
/// only before any syscall filter is applied (daemon boot).
pub fn runtime_sha256() -> Option<&'static str> {
    RUNTIME_SHA256
        .get_or_init(|| {
            let digest = std::env::current_exe()
                .ok()
                .and_then(|exe| file_sha256_exact(&exe));
            if digest.is_none() {
                tracing::warn!(
                    target: "gg_core::models",
                    "runtime identity unavailable: the executable could not be hashed"
                );
            }
            digest
        })
        .as_deref()
}

/// The cached digest if [`runtime_sha256`] already ran; never computes.
pub fn cached_runtime_sha256() -> Option<&'static str> {
    RUNTIME_SHA256.get().and_then(|digest| digest.as_deref())
}

/// Lowercase hex SHA-256 of the regular file at `path`, read through the
/// no-follow custody open with its length fixed at open time.
pub(crate) fn file_sha256_exact(path: &Path) -> Option<String> {
    let file = open_nofollow(path).ok()?;
    let size = file.current_len().ok()?;
    sha256_exact(file, size).ok()
}

#[cfg(test)]
#[path = "runtime_identity_tests.rs"]
mod tests;
