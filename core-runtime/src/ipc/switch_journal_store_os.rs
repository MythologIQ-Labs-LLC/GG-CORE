//! Platform file handling for the switch journal (sidecar of
//! `switch_journal_store.rs`). Unix: owner-only modes, `O_NOFOLLOW`, and
//! `O_DSYNC` appends so no `fsync` is needed under the seccomp allowlist.
//! Windows: `FILE_FLAG_WRITE_THROUGH` appends (no syscall filter applies).

use std::fs::OpenOptions;
use std::io;
use std::path::Path;

#[cfg(unix)]
pub(super) fn private_options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    options
}

#[cfg(not(unix))]
pub(super) fn private_options() -> OpenOptions {
    OpenOptions::new()
}

/// Make each append durable when `write` returns. Replaces (not adds to)
/// the custom flags, so `O_NOFOLLOW` is restated.
#[cfg(unix)]
pub(super) fn durable_append_flags(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(libc::O_NOFOLLOW | libc::O_DSYNC);
}

#[cfg(windows)]
pub(super) fn durable_append_flags(options: &mut OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
    options.custom_flags(FILE_FLAG_WRITE_THROUGH);
}

#[cfg(not(any(unix, windows)))]
pub(super) fn durable_append_flags(_options: &mut OpenOptions) {}

#[cfg(unix)]
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir(dir)
}

/// Best effort: persist the rename's directory entry (startup only).
#[cfg(unix)]
pub(super) fn sync_dir(dir: &Path) {
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(not(unix))]
pub(super) fn sync_dir(_dir: &Path) {}
