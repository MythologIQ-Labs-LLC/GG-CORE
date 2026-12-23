//! Startup recovery from a crash-stale Unix socket.
//!
//! A daemon that dies without its shutdown path (SIGKILL, OOM, power loss)
//! leaves its socket file behind, and `bind` then fails with `EADDRINUSE` on
//! every later start. systemd's `RuntimeDirectory=` hides this; a plain
//! `serve`, a supervising host and a container restarted inside the same Pod
//! (the `emptyDir` outlives the container) do not.
//!
//! The file is removed only when it is provably ours and provably dead:
//! its parent passes the same ownership rule as `bind`, the entry itself is a
//! socket owned by our effective uid, and two connection attempts are refused.
//! Anything else is left alone, and `bind` refuses it as before.
//!
//! This must run before the sandbox: the seccomp allowlist has no `connect`.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::listener::{remove_owned_socket, socket_parent, validate_socket_parent, SocketIdentity};

/// A daemon starting right now refuses connections between its `bind` and
/// `listen`. The second attempt comes this much later, so it is not mistaken
/// for a dead one.
const RECHECK_AFTER: Duration = Duration::from_millis(100);

/// Remove a crash-stale socket at `path`. `Ok(true)` when one was removed,
/// `Ok(false)` when there was nothing this daemon may remove.
pub fn reclaim_stale_socket(path: &str) -> io::Result<bool> {
    let Some(identity) = own_socket(path)? else {
        return Ok(false);
    };
    validate_socket_parent(path)?;
    // One reclaimer at a time, so two starting daemons cannot both judge the
    // old file and the slower one unlink the faster one's new socket.
    let parent = File::open(socket_parent(path))?;
    if unsafe { libc::flock(parent.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(false);
    }
    if !refuses_connections(path) {
        return Ok(false);
    }
    std::thread::sleep(RECHECK_AFTER);
    if !refuses_connections(path) || own_socket(path)? != Some(identity) {
        return Ok(false);
    }
    remove_owned_socket(path, identity)?;
    Ok(true)
}

/// The entry's identity when it is itself a socket (not a link to one) owned
/// by this daemon's effective uid.
fn own_socket(path: &str) -> io::Result<Option<SocketIdentity>> {
    let metadata = match std::fs::symlink_metadata(Path::new(path)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let ours = metadata.uid() == unsafe { libc::geteuid() };
    Ok((ours && metadata.file_type().is_socket()).then(|| (metadata.dev(), metadata.ino())))
}

/// Only `ECONNREFUSED` means no process is listening. A full backlog, a
/// permission error or an accepted connection all count as alive.
fn refuses_connections(path: &str) -> bool {
    matches!(UnixStream::connect(path), Err(e) if e.kind() == io::ErrorKind::ConnectionRefused)
}

#[cfg(test)]
#[path = "stale_socket_tests.rs"]
mod tests;
