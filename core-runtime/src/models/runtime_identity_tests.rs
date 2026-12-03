//! Runtime identity hashing through the shared custody helpers.

use sha2::{Digest, Sha256};

use super::*;

#[test]
fn temp_file_hashes_through_the_custody_helper() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.bin");
    std::fs::write(&path, b"runtime bytes").unwrap();
    let expected = hex::encode(Sha256::digest(b"runtime bytes"));
    assert_eq!(file_sha256_exact(&path), Some(expected));
}

#[test]
fn missing_or_nonregular_executable_yields_no_digest() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(file_sha256_exact(&dir.path().join("absent.bin")), None);
    assert_eq!(file_sha256_exact(dir.path()), None, "directory refused");
}

#[cfg(unix)]
#[test]
fn symlinked_executable_yields_no_digest() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.bin");
    std::fs::write(&real, b"runtime bytes").unwrap();
    let link = dir.path().join("link.bin");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(file_sha256_exact(&link), None);
    assert!(file_sha256_exact(&real).is_some(), "positive control");
}

/// Hashes the whole test executable once (slow in unoptimized builds).
#[test]
fn runtime_digest_is_computed_once_and_well_formed() {
    let first = runtime_sha256().expect("the test executable hashes");
    assert_eq!(first.len(), 64);
    assert!(first
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    let again = runtime_sha256().expect("cached");
    assert!(std::ptr::eq(first, again), "computed once and cached");
    assert_eq!(cached_runtime_sha256(), Some(first));
}
