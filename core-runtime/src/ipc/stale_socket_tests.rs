//! A crash-stale socket is reclaimed; everything else is left untouched.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixDatagram, UnixListener};
use std::path::PathBuf;

use super::reclaim_stale_socket;

fn private_dir() -> (tempfile::TempDir, PathBuf, String) {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join("serve.sock");
    let text = path.to_str().unwrap().to_owned();
    (root, path, text)
}

/// Dropping a std listener closes it without unlinking, as a killed daemon does.
fn leave_stale(path: &PathBuf) {
    drop(UnixListener::bind(path).unwrap());
    assert!(path.exists());
}

#[test]
fn a_stale_socket_is_removed_and_the_path_binds_again() {
    let (_root, path, text) = private_dir();
    leave_stale(&path);
    assert_eq!(
        UnixListener::bind(&path).unwrap_err().kind(),
        std::io::ErrorKind::AddrInUse,
        "control: without recovery the next start fails"
    );
    assert!(reclaim_stale_socket(&text).unwrap());
    assert!(!path.exists());
    UnixListener::bind(&path).unwrap();
}

#[test]
fn an_absent_path_is_a_no_op() {
    let (_root, _path, text) = private_dir();
    assert!(!reclaim_stale_socket(&text).unwrap());
}

#[test]
fn a_live_listener_is_never_removed() {
    let (_root, path, text) = private_dir();
    let live = UnixListener::bind(&path).unwrap();
    assert!(!reclaim_stale_socket(&text).unwrap());
    assert!(std::os::unix::net::UnixStream::connect(&path).is_ok());
    drop(live);
}

#[test]
fn regular_files_and_links_are_never_removed() {
    let (root, path, text) = private_dir();
    std::fs::write(&path, b"operator file").unwrap();
    assert!(!reclaim_stale_socket(&text).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"operator file");

    std::fs::remove_file(&path).unwrap();
    let target = root.path().join("other.sock");
    leave_stale(&target);
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(!reclaim_stale_socket(&text).unwrap());
    assert!(std::fs::symlink_metadata(&path).is_ok() && target.exists());
}

/// A bound datagram socket answers a stream `connect` with a type error, not
/// a refusal: it is alive and must stay.
#[test]
fn a_live_socket_of_another_type_is_never_removed() {
    let (_root, path, text) = private_dir();
    let live = UnixDatagram::bind(&path).unwrap();
    assert!(!reclaim_stale_socket(&text).unwrap());
    assert!(path.exists());
    drop(live);
}

#[test]
fn an_untrusted_parent_refuses_and_keeps_the_file() {
    let (root, path, text) = private_dir();
    leave_stale(&path);
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let error = reclaim_stale_socket(&text).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(path.exists());
}

/// While another process holds the directory lock, nothing is removed.
#[test]
fn a_concurrent_reclaimer_wins() {
    use std::os::fd::AsRawFd;
    let (root, path, text) = private_dir();
    leave_stale(&path);
    let other = std::fs::File::open(root.path()).unwrap();
    assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX) }, 0);
    assert!(!reclaim_stale_socket(&text).unwrap());
    assert!(path.exists());
    drop(other);
    assert!(reclaim_stale_socket(&text).unwrap());
}
