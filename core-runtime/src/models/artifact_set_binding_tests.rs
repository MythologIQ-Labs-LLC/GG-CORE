//! Model-free binding of a pinned artifact set to a recorded load source.

use std::path::PathBuf;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::*;
use crate::models::lifecycle::ModelBackend;

const WEIGHTS: &[u8] = b"fixture weights bytes";
const TOKENIZER: &[u8] = b"{\"fixture\":\"tokenizer\"}";

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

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
    json!({ "role": role, "path": path, "size_bytes": bytes.len(), "sha256": digest_of(bytes) })
}

fn manifest(assets: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({ "schema_version": 1, "assets": assets })).unwrap()
}

/// What an operator load records for `path` holding `bytes`.
fn source(path: &str, bytes: &[u8]) -> ModelSource {
    ModelSource {
        relative_path: path.into(),
        sha256: digest_of(bytes),
        backend: ModelBackend::Gguf,
        artifact_set: None,
    }
}

fn staged() -> (tempfile::TempDir, ModelLoader) {
    stage(&[("models/w.gguf", WEIGHTS), ("tokenizers/t.json", TOKENIZER)])
}

fn full_set() -> Vec<u8> {
    manifest(vec![
        asset("weights", "models/w.gguf", WEIGHTS),
        asset("tokenizer", "tokenizers/t.json", TOKENIZER),
    ])
}

#[test]
fn set_naming_exactly_the_loaded_weights_binds() {
    let (_dir, loader) = staged();
    let bytes = full_set();
    let mut src = source("models/w.gguf", WEIGHTS);
    src.bind_artifact_set(&loader, &bytes, &digest_of(&bytes))
        .expect("binds");
    let expected = digest_of(&bytes);
    assert_eq!(src.artifact_set_sha256(), Some(expected.as_str()));
    let binding = src.artifact_set.as_ref().expect("bound");
    assert_eq!(
        &binding.manifest[..],
        &bytes[..],
        "manifest kept for recovery"
    );
}

#[test]
fn set_verified_for_other_bytes_than_the_load_does_not_bind() {
    // The staged file now verifies, but the load recorded different bytes.
    let (_dir, loader) = staged();
    let bytes = full_set();
    let mut src = source("models/w.gguf", b"the bytes that were loaded");
    src.artifact_set = Some(ArtifactSetBinding {
        sha256: "stale".into(),
        manifest: Arc::from(&b"{}"[..]),
    });
    let refused = src.bind_artifact_set(&loader, &bytes, &digest_of(&bytes));
    assert_eq!(refused, Err(ArtifactSetError::WeightsNotBound));
    assert_eq!(src.artifact_set, None, "cleared, fail closed");
}

#[test]
fn set_naming_another_path_does_not_bind() {
    let (_dir, loader) = staged();
    let bytes = full_set();
    for path in ["models/other.gguf", "models/./w.gguf", "models/W.gguf"] {
        let src = source(path, WEIGHTS);
        let pin = digest_of(&bytes);
        assert_eq!(
            bind_artifact_set(&loader, &bytes, &pin, &src),
            Err(ArtifactSetError::WeightsNotBound),
            "{path}"
        );
    }
}

#[test]
fn set_with_two_weights_entries_is_ambiguous_and_does_not_bind() {
    let (_dir, loader) = stage(&[("models/w.gguf", WEIGHTS), ("models/x.gguf", WEIGHTS)]);
    let bytes = manifest(vec![
        asset("weights", "models/w.gguf", WEIGHTS),
        asset("weights", "models/x.gguf", WEIGHTS),
    ]);
    let src = source("models/w.gguf", WEIGHTS);
    assert_eq!(
        bind_artifact_set(&loader, &bytes, &digest_of(&bytes), &src),
        Err(ArtifactSetError::WeightsNotBound)
    );
}

#[test]
fn unverifiable_set_does_not_bind() {
    let (dir, loader) = staged();
    let bytes = full_set();
    let mut src = source("models/w.gguf", WEIGHTS);
    let wrong_pin = digest_of(b"another manifest");
    assert_eq!(
        src.bind_artifact_set(&loader, &bytes, &wrong_pin),
        Err(ArtifactSetError::DigestMismatch)
    );
    // A listed non-weights asset that is missing refuses the whole set.
    std::fs::remove_file(dir.path().join("tokenizers/t.json")).unwrap();
    assert_eq!(
        src.bind_artifact_set(&loader, &bytes, &digest_of(&bytes)),
        Err(ArtifactSetError::AssetUnavailable(1))
    );
    assert_eq!(src.artifact_set, None);
}
