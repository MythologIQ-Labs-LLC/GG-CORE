//! Tests for manifest hash verification and load-time file identity.

use super::*;
use crate::models::manifest::{ModelArchitecture, ModelCapability, ModelManifest};

// sha256("hello world") — fixed vector.
const HELLO_SHA: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

fn manifest_with(sha256: &str) -> ModelManifest {
    ModelManifest {
        model_id: "m".into(),
        name: "m".into(),
        version: "1.0.0".into(),
        capabilities: vec![ModelCapability::TextGeneration],
        sha256: sha256.into(),
        size_bytes: 11,
        architecture: ModelArchitecture::Gguf,
        license: "Apache-2.0".into(),
        labels: None,
        shards: Vec::new(),
    }
}

fn hello_file(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let p = dir.path().join("model.gguf");
    std::fs::write(&p, b"hello world").unwrap();
    p
}

#[test]
fn matching_hash_passes() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    assert_eq!(file_sha256_hex(&p).unwrap(), HELLO_SHA);
    verify_manifest_hash(&p, &manifest_with(HELLO_SHA)).unwrap();
}

#[test]
fn correct_hash_with_incorrect_declared_size_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = hello_file(&dir);
    for wrong_size in [0_u64, 10, 12, u64::MAX] {
        let mut manifest = manifest_with(HELLO_SHA);
        manifest.size_bytes = wrong_size;
        let error = verify_manifest_hash(&file, &manifest).unwrap_err();
        assert!(
            error.to_string().contains("size mismatch"),
            "declared size {wrong_size} must not be accepted: {error}"
        );
    }
    verify_manifest_hash(&file, &manifest_with(HELLO_SHA))
        .expect("matching file size and SHA must remain accepted");
}

#[test]
fn uppercase_declared_hash_passes() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    verify_manifest_hash(&p, &manifest_with(&HELLO_SHA.to_uppercase())).unwrap();
}

#[test]
fn mismatched_hash_fails_loud() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let bad = "a".repeat(64);
    let err = verify_manifest_hash(&p, &manifest_with(&bad)).unwrap_err();
    assert!(err.to_string().contains("hash mismatch"), "got: {err}");
}

#[test]
fn tampered_file_fails_after_manifest_written() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    std::fs::write(&p, b"hello w0rld").unwrap(); // tamper
    let err = verify_manifest_hash(&p, &manifest_with(HELLO_SHA)).unwrap_err();
    assert!(err.to_string().contains("hash mismatch"));
}

#[test]
fn missing_file_fails_loud() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("absent.gguf");
    assert!(file_sha256_hex(&p).is_err());
}

#[test]
fn identity_is_stable_while_the_file_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let identity = verify_manifest_hash(&p, &manifest_with(HELLO_SHA)).unwrap();
    check_identity_unchanged(&p, &identity).unwrap();
}

#[test]
fn identity_detects_a_file_swapped_in_after_hashing() {
    // Hash → attacker renames a different file over the path → load.
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let identity = verify_manifest_hash(&p, &manifest_with(HELLO_SHA)).unwrap();
    let other = dir.path().join("other.gguf");
    std::fs::write(&other, b"hello world").unwrap(); // same bytes, different file
    std::fs::rename(&other, &p).unwrap();
    let err = check_identity_unchanged(&p, &identity).unwrap_err();
    assert!(
        err.to_string().contains("changed during load"),
        "got: {err}"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_model_file_is_refused_for_hashing() {
    let dir = tempfile::tempdir().unwrap();
    let real = hello_file(&dir);
    let link = dir.path().join("link.gguf");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let err = file_sha256_hex(&link).unwrap_err();
    assert!(err.to_string().contains("symbolic link"), "got: {err}");
}

#[cfg(unix)]
#[test]
fn identity_detects_a_symlink_swapped_in_after_hashing() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let identity = verify_manifest_hash(&p, &manifest_with(HELLO_SHA)).unwrap();
    let elsewhere = dir.path().join("elsewhere.bin");
    std::fs::write(&elsewhere, b"hello world").unwrap();
    std::fs::remove_file(&p).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &p).unwrap();
    assert!(check_identity_unchanged(&p, &identity).is_err());
}

/// Windows: create a file symlink, or report that this host forbids it
/// (unprivileged, Developer Mode off). The refusal tests then skip loudly.
#[cfg(windows)]
/// Create a file symlink for a Windows custody test. Without symlink
/// privilege the test must not report a vacuous pass: it fails unless the
/// operator explicitly opts in to skipping with `GG_CORE_ALLOW_SYMLINK_SKIP=1`.
fn windows_symlink(target: &std::path::Path, link: &std::path::Path) -> bool {
    match std::os::windows::fs::symlink_file(target, link) {
        Ok(()) => true,
        Err(e) if std::env::var("GG_CORE_ALLOW_SYMLINK_SKIP").as_deref() == Ok("1") => {
            eprintln!("SKIP (explicit opt-in): cannot create Windows symlink: {e}");
            false
        }
        Err(e) => panic!(
            "cannot create Windows symlink ({e}); grant symlink privilege or set \
             GG_CORE_ALLOW_SYMLINK_SKIP=1 to skip explicitly"
        ),
    }
}

#[cfg(windows)]
#[test]
fn windows_symlinked_model_file_is_refused_for_hashing() {
    let dir = tempfile::tempdir().unwrap();
    let real = hello_file(&dir);
    let link = dir.path().join("link.gguf");
    if !windows_symlink(&real, &link) {
        return;
    }
    let err = hash_file(&link).unwrap_err().to_string();
    assert!(err.contains("reparse point"), "{err}");
    assert!(hash_file(&real).is_ok(), "regular file must still hash");
}

#[cfg(windows)]
#[test]
fn windows_identity_detects_a_symlink_swapped_in_after_hashing() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let (_, identity) = hash_file(&p).unwrap();
    let elsewhere = dir.path().join("other.gguf");
    std::fs::write(&elsewhere, b"hello world").unwrap();
    std::fs::remove_file(&p).unwrap();
    if !windows_symlink(&elsewhere, &p) {
        return;
    }
    assert!(check_identity_unchanged(&p, &identity).is_err());
}

#[test]
fn directory_is_refused_by_shared_open() {
    let dir = tempfile::tempdir().unwrap();
    let error = open_nofollow(dir.path()).unwrap_err().to_string();
    assert!(error.contains("regular file"), "{error}");
}

#[cfg(windows)]
#[test]
fn windows_identity_refuses_link_to_same_hashed_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = hello_file(&dir);
    let (_, identity) = hash_file(&p).unwrap();
    let moved = dir.path().join("same-file.gguf");
    std::fs::rename(&p, &moved).unwrap();
    check_identity_unchanged(&moved, &identity).unwrap();
    if !windows_symlink(&moved, &p) {
        return;
    }
    let error = check_identity_unchanged(&p, &identity)
        .unwrap_err()
        .to_string();
    assert!(error.contains("reparse point"), "{error}");
}
