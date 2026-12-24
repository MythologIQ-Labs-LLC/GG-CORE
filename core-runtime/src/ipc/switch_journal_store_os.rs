//! Platform file handling for the switch journal (sidecar of
//! `switch_journal_store.rs`).
//!
//! - Unix: created `0700`/`0600`; every open is `O_NOFOLLOW`; each opened
//!   descriptor is checked with `fstat` (kind, no group/world write, owner
//!   is the euid); appends are `O_DSYNC` so no `fsync` is needed under the
//!   seccomp allowlist; the directory is fsynced (fail closed) after the
//!   startup creation and rename.
//! - Windows: the directory is created with a protected, owner-only DACL
//!   (`switch_journal_store_win.rs`) that files inherit; appends are
//!   `FILE_FLAG_WRITE_THROUGH`; the startup rename is `MoveFileExW` with
//!   `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`; files are opened
//!   with `FILE_FLAG_OPEN_REPARSE_POINT`, so a symlink is opened as itself
//!   and refused as not a regular file. Gap: an already existing directory
//!   or file is not ACL-verified on open (no owner/DACL check on Windows).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

#[cfg(windows)]
#[path = "switch_journal_store_win.rs"]
mod win;

#[cfg(unix)]
pub(super) fn private_options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    options
}

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[cfg(windows)]
pub(super) fn private_options() -> OpenOptions {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options
}

#[cfg(not(any(unix, windows)))]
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
    options.custom_flags(FILE_FLAG_WRITE_THROUGH | FILE_FLAG_OPEN_REPARSE_POINT);
}

#[cfg(not(any(unix, windows)))]
pub(super) fn durable_append_flags(_options: &mut OpenOptions) {}

#[cfg(unix)]
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(windows)]
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    win::create_owner_only_dir(dir)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir(dir)
}

/// Refuse a descriptor that is the wrong kind, writable by group or world,
/// or owned by another uid than this process's euid (`fstat` on the fd).
#[cfg(unix)]
fn check_private(file: &File, want_dir: bool) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    let kind = if want_dir {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if kind && meta.mode() & 0o022 == 0 && meta.uid() == euid {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "switch journal path is not private: wrong type, group/world-writable, \
         or not owned by the daemon user",
    ))
}

#[cfg(unix)]
pub(super) fn check_private_file(file: &File) -> io::Result<()> {
    check_private(file, false)
}

/// Open the directory itself without following a symlink, then check it.
#[cfg(unix)]
pub(super) fn check_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)?;
    check_private(&handle, true)
}

#[cfg(not(unix))]
pub(super) fn check_private_file(file: &File) -> io::Result<()> {
    if file.metadata()?.is_file() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "switch journal path is not a regular file",
    ))
}

#[cfg(not(unix))]
pub(super) fn check_private_dir(_dir: &Path) -> io::Result<()> {
    Ok(()) // see the module docs: Windows relies on the creation DACL
}

#[cfg(windows)]
pub(super) fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    win::move_replace_write_through(from, to)
}

#[cfg(not(windows))]
pub(super) fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
}

/// Persist directory entries (a created file or directory, a rename) by
/// fsyncing the directory. Startup only, before the sandbox (no fsync in
/// the seccomp allowlist). A failure is an error: the journal fails closed
/// rather than appending to an entry that may not survive a crash.
#[cfg(unix)]
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Windows: directory entries are made durable by write-through creation
/// and MOVEFILE_WRITE_THROUGH; there is no directory handle to flush.
#[cfg(not(unix))]
pub(super) fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}
