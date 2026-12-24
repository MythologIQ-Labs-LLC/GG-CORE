//! Platform listeners for the IPC server loop.
//!
//! - Unix: a filesystem socket, created owner-only (`0600`) so the IPC
//!   boundary is the daemon's user. A client must still complete the token
//!   handshake; the mode is defense in depth and is set immediately after
//!   `bind` (the umask-governed window before it is sub-millisecond and
//!   still gated by the handshake).
//! - Windows: a named pipe. The first instance is created with
//!   `first_pipe_instance(true)` so an already-existing pipe of the same
//!   name (a squatter impersonating the daemon) fails startup instead of
//!   being silently joined; remote clients are rejected. The default pipe
//!   DACL grants write (and so duplex connect) only to the creator,
//!   Administrators and SYSTEM.

#[cfg(windows)]
use std::collections::VecDeque;
use std::sync::Arc;

use tokio::sync::watch;

use super::connections::{ConnectionPool, IpcServerConfig};
use super::handler::IpcHandler;
use super::server::{spawn_connection, ServerError};

/// Permission bits applied to the Unix socket file after bind.
#[cfg(unix)]
pub(crate) const SOCKET_MODE: u32 = 0o600;

/// Identity of one bound filesystem socket, for conservative cleanup.
#[cfg(unix)]
pub(super) type SocketIdentity = (u64, u64);

/// Relative sockets use the current directory as their parent.
#[cfg(unix)]
pub(super) fn socket_parent(path: &str) -> &std::path::Path {
    std::path::Path::new(path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."))
}

/// Reject an untrusted socket-parent pathname before binding. The inode
/// checks on cleanup cannot prevent another principal replacing our socket
/// in a group/world-writable directory or swapping a symlinked parent.
#[cfg(unix)]
pub(super) fn validate_socket_parent(path: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = std::fs::symlink_metadata(socket_parent(path))?;
    // A root daemon can bind inside an attacker-owned 0700 directory.
    // Permission bits alone therefore cannot establish ownership of the path.
    // Only a directory owned by our effective uid can host our socket.
    let effective_uid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_dir()
        || !trusted_socket_parent(metadata.permissions().mode(), metadata.uid(), effective_uid)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "IPC socket parent must be a real directory owned by the daemon and not writable by group/others",
        ));
    }
    Ok(())
}

/// True only when the directory owner is the daemon and no other local
/// principal has group/other write access. An untrusted owner can replace
/// entries in a 0700 directory even though its permission bits look private.
#[cfg(unix)]
fn trusted_socket_parent(mode: u32, owner_uid: u32, effective_uid: u32) -> bool {
    owner_uid == effective_uid && mode & 0o022 == 0
}

/// Bind without deleting an occupied path. The prior unconditional unlink
/// could erase an ordinary file or disconnect another daemon's live listener.
/// `stale_socket.rs` removes a provably dead socket earlier, before the sandbox;
/// whatever is still here at `bind` is refused.
#[cfg(unix)]
fn bind_owned_socket(path: &str) -> std::io::Result<(tokio::net::UnixListener, SocketIdentity)> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

    validate_socket_parent(path)?;
    let listener = tokio::net::UnixListener::bind(path)?;
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "IPC path was replaced during socket startup",
        ));
    }
    let identity = (metadata.dev(), metadata.ino());
    if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(SOCKET_MODE))
    {
        let _ = remove_owned_socket(path, identity);
        return Err(error);
    }
    Ok((listener, identity))
}

/// Remove only the original socket, never a replacement file, symlink or a
/// subsequent listener at the same path. Check before unlinking; the socket
/// parent directory must remain under the operator's control. Startup
/// refuses writable or symlinked immediate parent paths.
#[cfg(unix)]
pub(super) fn remove_owned_socket(path: &str, identity: SocketIdentity) -> std::io::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    match std::fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.file_type().is_socket() && (metadata.dev(), metadata.ino()) == identity =>
        {
            std::fs::remove_file(path)
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Run the IPC server on Unix (Unix domain socket).
#[cfg(unix)]
pub async fn run_server(
    socket_path: String,
    handler: Arc<IpcHandler>,
    connections: Arc<ConnectionPool>,
    mut shutdown_rx: watch::Receiver<bool>,
    ipc_config: IpcServerConfig,
) -> Result<(), ServerError> {
    let (listener, owned_socket) = bind_owned_socket(&socket_path)?;
    eprintln!(
        "IPC server listening on {} (mode {:o})",
        socket_path, SOCKET_MODE
    );

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, _)) => spawn_connection(
                        stream, &handler, &connections, ipc_config.max_frame_size,
                    ),
                    Err(e) => eprintln!("Accept error: {}", e),
                }
            }
            _ = shutdown_rx.changed() => {
                eprintln!("IPC server shutting down");
                break;
            }
        }
    }

    remove_owned_socket(&socket_path, owned_socket)?;
    Ok(())
}

/// Run the IPC server on Windows (named pipes).
#[cfg(windows)]
pub async fn run_server(
    pipe_name: String,
    handler: Arc<IpcHandler>,
    connections: Arc<ConnectionPool>,
    mut shutdown_rx: watch::Receiver<bool>,
    ipc_config: IpcServerConfig,
) -> Result<(), ServerError> {
    use tokio::net::windows::named_pipe::ServerOptions;

    // Claim the name first (anti-squatting) and keep a bounded pool of
    // unconnected instances available *before* clients arrive. A single
    // waiting instance loses concurrent CreateFile calls with ERROR_PIPE_BUSY
    // during the accept/re-arm gap. Never remove first_pipe_instance(true)
    // from the very first create; every later instance has the same default
    // local-only DACL and reject_remote_clients policy.
    const MAX_PENDING_PIPE_INSTANCES: usize = 16;
    let backlog = connections
        .max_connections()
        .clamp(1, MAX_PENDING_PIPE_INSTANCES);
    let mut pending = VecDeque::with_capacity(backlog);
    pending.push_back(
        ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&pipe_name)?,
    );
    let new_instance = || {
        ServerOptions::new()
            .first_pipe_instance(false)
            .reject_remote_clients(true)
            .create(&pipe_name)
    };
    for _ in 1..backlog {
        pending.push_back(new_instance()?);
    }
    eprintln!(
        "IPC server listening on {} (pending instances {})",
        pipe_name, backlog
    );

    loop {
        // Some clients can have attached to a standby instance already;
        // Tokio connect() handles ERROR_PIPE_CONNECTED in that case.
        let server = pending
            .pop_front()
            .expect("Windows named-pipe backlog must remain nonempty");
        tokio::select! {
            result = server.connect() => {
                // Replenish before spawning a handler, including after errors.
                // Standby instances preserve availability during bursts; no
                // client-side retries may bypass auth or the connection cap.
                pending.push_back(new_instance()?);
                match result {
                    Ok(()) => spawn_connection(
                        server, &handler, &connections, ipc_config.max_frame_size,
                    ),
                    Err(e) => eprintln!("Pipe connect error: {}", e),
                }
            }
            _ = shutdown_rx.changed() => {
                eprintln!("IPC server shutting down");
                break;
            }
        }
    }

    Ok(())
}

#[cfg(all(test, unix))]
#[path = "listener_tests.rs"]
mod tests;
