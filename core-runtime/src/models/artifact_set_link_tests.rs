//! Symlink and Windows reparse-point refusal for artifact-set verification
//! and the model loader's custody open (#50 gap 4). A test that cannot create
//! its link prints an explicit `NOT RUN` line and returns; it never passes
//! vacuously. Unix link creation is expected to work and panics otherwise.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;

const BYTES: &[u8] = b"fixture weights";

fn stage() -> (tempfile::TempDir, ModelLoader) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::create_dir(dir.path().join("tokenizers")).unwrap();
    std::fs::write(dir.path().join("models/real.gguf"), BYTES).unwrap();
    let loader = ModelLoader::new(PathBuf::from(dir.path()));
    (dir, loader)
}

fn verify_weights_at(loader: &ModelLoader, path: &str) -> Result<String, ArtifactSetError> {
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "assets": [{
            "role": "weights", "path": path,
            "size_bytes": BYTES.len(), "sha256": hex::encode(Sha256::digest(BYTES))
        }]
    }))
    .unwrap();
    let pin = hex::encode(Sha256::digest(&manifest));
    verify_artifact_set(loader, &manifest, &pin)
}

/// `false` (after a `NOT RUN` line) only when Windows denies the privilege.
fn file_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    privilege_or_panic(made)
}

fn dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(target, link);
    privilege_or_panic(made)
}

fn privilege_or_panic(made: std::io::Result<()>) -> bool {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    match made {
        Ok(()) => true,
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => {
            println!("NOT RUN: symlink privilege unavailable ({e})");
            false
        }
        Err(e) => panic!("cannot create test link: {e}"),
    }
}

#[test]
fn symlinked_asset_inside_the_root_is_refused() {
    let (dir, loader) = stage();
    assert!(
        verify_weights_at(&loader, "models/real.gguf").is_ok(),
        "control"
    );
    let real = dir.path().join("models/real.gguf");
    if !file_link(&real, &dir.path().join("models/w.gguf")) {
        return;
    }
    assert_eq!(
        verify_weights_at(&loader, "models/w.gguf"),
        Err(ArtifactSetError::AssetUnavailable(0))
    );
}

#[test]
fn symlinked_asset_escaping_the_root_is_refused() {
    let (dir, loader) = stage();
    let outside = dir.path().join("outside.gguf");
    std::fs::write(&outside, BYTES).unwrap();
    if !file_link(&outside, &dir.path().join("models/w.gguf")) {
        return;
    }
    assert_eq!(
        verify_weights_at(&loader, "models/w.gguf"),
        Err(ArtifactSetError::AssetUnavailable(0))
    );
}

#[test]
fn directory_link_escaping_the_root_is_refused() {
    let (dir, loader) = stage();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("w.gguf"), BYTES).unwrap();
    if !dir_link(&outside, &dir.path().join("models/sub")) {
        return;
    }
    assert_eq!(
        verify_weights_at(&loader, "models/sub/w.gguf"),
        Err(ArtifactSetError::AssetUnavailable(0))
    );
}

#[test]
fn loader_custody_open_refuses_a_symlinked_model() {
    let (dir, loader) = stage();
    let real = dir.path().join("models/real.gguf");
    if !file_link(&real, &dir.path().join("models/w.gguf")) {
        return;
    }
    let path = loader.validate_path("models/w.gguf").expect("contained");
    let error = loader.load_mapped(&path).err().expect("link refused");
    let text = error.to_string();
    assert!(
        text.contains("symbolic link") || text.contains("reparse point"),
        "{text}"
    );
    let real_path = loader.validate_path("models/real.gguf").unwrap();
    assert_eq!(loader.load_mapped(&real_path).unwrap().as_bytes(), BYTES);
}

/// An NTFS junction needs no symlink privilege; created with the system
/// `mklink /J` (std has no junction API). Escaping the root is refused.
#[cfg(windows)]
#[test]
fn windows_junction_escaping_the_root_is_refused() {
    let (dir, loader) = stage();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("w.gguf"), BYTES).unwrap();
    let junction = dir.path().join("models").join("junction");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output();
    if !matches!(&made, Ok(out) if out.status.success()) {
        println!("NOT RUN: junction creation unavailable ({made:?})");
        return;
    }
    assert_eq!(
        verify_weights_at(&loader, "models/junction/w.gguf"),
        Err(ArtifactSetError::AssetUnavailable(0))
    );
}
