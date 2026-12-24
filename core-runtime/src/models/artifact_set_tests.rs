//! Model-free tests for offline artifact-set inventory verification.

use super::*;
use serde_json::{json, Value};
use std::path::PathBuf;

const WEIGHTS: &[u8] = b"fixture weights bytes";
const TOKENIZER: &[u8] = b"{\"fixture\":\"tokenizer\"}";

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Stage files under a temporary base with canonical `models/`/`tokenizers/`.
fn stage(files: &[(&str, &[u8])]) -> (tempfile::TempDir, ModelLoader) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::create_dir(dir.path().join("tokenizers")).unwrap();
    for (relative, bytes) in files {
        std::fs::write(dir.path().join(relative), bytes).unwrap();
    }
    let loader = ModelLoader::new(PathBuf::from(dir.path()));
    (dir, loader)
}

fn asset(role: &str, path: &str, bytes: &[u8]) -> Value {
    json!({
        "role": role,
        "path": path,
        "size_bytes": bytes.len(),
        "sha256": digest_of(bytes)
    })
}

fn weights() -> Value {
    asset("weights", "models/w.gguf", WEIGHTS)
}

fn manifest(assets: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({ "schema_version": 1, "assets": assets })).unwrap()
}

fn verify(loader: &ModelLoader, bytes: &[u8]) -> Result<String, ArtifactSetError> {
    verify_artifact_set(loader, bytes, &digest_of(bytes))
}

/// Path descriptors are refused before any file-system access.
fn assert_path_refused(path: &str) {
    let (_dir, loader) = stage(&[]);
    let bytes = manifest(vec![weights(), asset("labels", path, b"labels")]);
    assert_eq!(
        verify(&loader, &bytes).err(),
        Some(ArtifactSetError::InvalidAsset(1)),
        "path {path:?}"
    );
}

#[test]
fn valid_set_verifies_and_returns_manifest_digest() {
    let (_dir, loader) = stage(&[("models/w.gguf", WEIGHTS), ("tokenizers/t.json", TOKENIZER)]);
    let bytes = manifest(vec![
        weights(),
        asset("tokenizer", "tokenizers/t.json", TOKENIZER),
    ]);
    let digest = verify(&loader, &bytes).expect("staged set verifies");
    assert_eq!(digest, digest_of(&bytes));
}

#[test]
fn manifest_pin_schema_and_unknown_fields_are_refused() {
    let (_dir, loader) = stage(&[("models/w.gguf", WEIGHTS)]);
    let bytes = manifest(vec![weights()]);
    let other = digest_of(b"another manifest");
    assert_eq!(
        verify_artifact_set(&loader, &bytes, &other).err(),
        Some(ArtifactSetError::DigestMismatch)
    );
    let upper = digest_of(&bytes).to_ascii_uppercase();
    assert_eq!(
        verify_artifact_set(&loader, &bytes, &upper).err(),
        Some(ArtifactSetError::InvalidPin)
    );
    let schema = json!({ "schema_version": 2, "assets": [weights()] });
    let schema = serde_json::to_vec(&schema).unwrap();
    assert_eq!(
        verify(&loader, &schema).err(),
        Some(ArtifactSetError::UnsupportedSchema)
    );
    let mut extra = weights();
    extra["optional"] = json!(true);
    assert_eq!(
        verify(&loader, &manifest(vec![extra])).err(),
        Some(ArtifactSetError::InvalidJson)
    );
}

#[test]
fn traversal_and_non_portable_paths_are_refused() {
    for path in [
        "models/../tokenizers/t.json",
        "../models/w.gguf",
        "models/./w.gguf",
        "models/..",
        "/models/w.gguf",
        "models\\..\\w.gguf",
        "models//w.gguf",
        "models/",
        "other/w.gguf",
        "models/w.gguf.",
        "models/w:stream",
        "models/w gguf",
    ] {
        assert_path_refused(path);
    }
    assert_path_refused(&format!("models/{}", "a".repeat(256)));
    assert_path_refused(&format!("models/{}", ["a"; 300].join("/")));
}

#[test]
fn windows_device_names_are_refused_before_file_access() {
    for path in [
        "models/CON",
        "models/con.txt",
        "models/PRN",
        "models/AUX.json",
        "models/NUL",
        "tokenizers/nul.json",
        "models/COM1",
        "models/com9.bin",
        "models/LPT1",
        "models/lpt3.tar.gz",
        "models/NUL/w.gguf",
    ] {
        assert_path_refused(path);
    }
}

#[test]
fn device_name_rule_is_exact_not_prefix_based() {
    for allowed in ["CONSOLE", "con_x.bin", "COM10", "COMX", "LPT", "nulls.json"] {
        assert!(portable_component(allowed), "{allowed} should be allowed");
    }
    for refused in ["CON", "aux", "Com0", "lpt9.x", ".", "..", "a."] {
        assert!(!portable_component(refused), "{refused} should be refused");
    }
}

#[test]
fn duplicate_and_case_aliased_paths_are_refused() {
    let (_dir, loader) = stage(&[]);
    let cases = [
        asset("labels", "models/w.gguf", b"labels"),
        asset("labels", "models/W.GGUF", b"labels"),
        asset("labels", "MODELS/w.gguf", b"labels"),
    ];
    for (index, alias) in cases.into_iter().enumerate() {
        let bytes = manifest(vec![weights(), alias]);
        let expected = if index == 2 {
            ArtifactSetError::InvalidAsset(1)
        } else {
            ArtifactSetError::DuplicatePath(1)
        };
        assert_eq!(
            verify(&loader, &bytes).err(),
            Some(expected),
            "case {index}"
        );
    }
}

#[test]
fn size_mismatch_is_refused() {
    let (_dir, loader) = stage(&[("models/w.gguf", WEIGHTS)]);
    for declared in [WEIGHTS.len() + 1, WEIGHTS.len() - 1] {
        let mut entry = weights();
        entry["size_bytes"] = json!(declared);
        assert_eq!(
            verify(&loader, &manifest(vec![entry])).err(),
            Some(ArtifactSetError::SizeMismatch(0))
        );
    }
}

#[test]
fn digest_mismatch_is_refused() {
    let (_dir, loader) = stage(&[("models/w.gguf", WEIGHTS)]);
    let mut same_length = WEIGHTS.to_vec();
    same_length[0] ^= 0xff;
    let mut entry = weights();
    entry["sha256"] = json!(digest_of(&same_length));
    assert_eq!(
        verify(&loader, &manifest(vec![entry])).err(),
        Some(ArtifactSetError::AssetDigestMismatch(0))
    );
}

#[test]
fn missing_or_nonregular_asset_is_unavailable() {
    let (dir, loader) = stage(&[("models/w.gguf", WEIGHTS)]);
    std::fs::create_dir(dir.path().join("models/dir.bin")).unwrap();
    let missing = asset("labels", "models/absent.json", b"labels");
    let directory = asset("labels", "models/dir.bin", b"labels");
    for entry in [missing, directory] {
        assert_eq!(
            verify(&loader, &manifest(vec![weights(), entry])).err(),
            Some(ArtifactSetError::AssetUnavailable(1))
        );
    }
}

#[test]
fn inventory_count_and_size_caps_are_refused() {
    let (_dir, loader) = stage(&[]);
    let many = (0..=MAX_ASSETS)
        .map(|i| asset("weights", &format!("models/w{i}.gguf"), WEIGHTS))
        .collect();
    assert_eq!(
        verify(&loader, &manifest(many)).err(),
        Some(ArtifactSetError::InvalidCount)
    );
    let no_weights = manifest(vec![asset("tokenizer", "tokenizers/t.json", TOKENIZER)]);
    assert_eq!(
        verify(&loader, &no_weights).err(),
        Some(ArtifactSetError::InvalidCount)
    );
    assert_eq!(
        verify(&loader, &manifest(vec![])).err(),
        Some(ArtifactSetError::InvalidCount)
    );
    let oversized = vec![b' '; MAX_ARTIFACT_MANIFEST_BYTES + 1];
    assert_eq!(
        verify(&loader, &oversized).err(),
        Some(ArtifactSetError::ManifestTooLarge)
    );
}

#[test]
fn zero_or_unbounded_declared_sizes_are_refused() {
    let (_dir, loader) = stage(&[]);
    for size in [0, u64::MAX] {
        let mut entry = weights();
        entry["size_bytes"] = json!(size);
        assert_eq!(
            verify(&loader, &manifest(vec![entry])).err(),
            Some(ArtifactSetError::InvalidAsset(0))
        );
    }
}
