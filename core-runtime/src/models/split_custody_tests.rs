//! Split GGUF custody over synthetic split files on disk.

use std::path::{Path, PathBuf};

use super::*;
use crate::engine::gguf::offload_projection::gguf_dir::tests::Synth;
use crate::models::integrity::file_sha256_hex;
use crate::models::manifest::{ModelArchitecture, ModelCapability};

fn split_file(no: u16, total: Option<i32>, tensor: &str) -> Vec<u8> {
    let mut synth = Synth::new()
        .kv_raw("split.no", 2, &no.to_le_bytes())
        .kv_raw("split.count", 2, &2u16.to_le_bytes());
    if let Some(total) = total {
        synth = synth.kv_raw("split.tensors.count", 5, &total.to_le_bytes());
    }
    synth.tensor(tensor, 40).build()
}

/// Write a valid two-file model; returns (first, second).
fn two_files(dir: &Path) -> (PathBuf, PathBuf) {
    let first = dir.join("q-00001-of-00002.gguf");
    let second = dir.join("q-00002-of-00002.gguf");
    std::fs::write(&first, split_file(0, Some(2), "token_embd.weight")).expect("first");
    std::fs::write(&second, split_file(1, None, "per_layer_token_embd.weight")).expect("second");
    (first, second)
}

fn shard_for(path: &Path) -> ShardManifest {
    ShardManifest {
        file: path.file_name().unwrap().to_str().unwrap().into(),
        sha256: file_sha256_hex(path).expect("hash"),
        size_bytes: std::fs::metadata(path).expect("stat").len(),
    }
}

fn manifest(shards: Vec<ShardManifest>) -> ModelManifest {
    ModelManifest {
        model_id: "q".into(),
        name: "q".into(),
        version: "1".into(),
        capabilities: vec![ModelCapability::TextGeneration],
        sha256: "0".repeat(64),
        size_bytes: 1,
        architecture: ModelArchitecture::Gguf,
        license: "Apache-2.0".into(),
        labels: None,
        shards,
    }
}

#[test]
fn single_file_models_need_no_shards() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("plain.gguf");
    std::fs::write(&path, Synth::new().tensor("a", 40).build()).expect("write");
    assert!(verify_companions(&path, None).expect("single").is_empty());
    let extra = manifest(vec![shard_for(&path)]);
    assert!(
        verify_companions(&path, Some(&extra)).is_err(),
        "shards on a single file"
    );
}

#[test]
fn a_split_model_without_a_manifest_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let (first, _) = two_files(dir.path());
    let error = verify_companions(&first, None).expect_err("no manifest");
    assert!(error.to_string().contains("requires a manifest"), "{error}");
}

#[test]
fn pinned_split_files_pass_and_are_rechecked() {
    let dir = tempfile::tempdir().expect("dir");
    let (first, second) = two_files(dir.path());
    let pinned = manifest(vec![shard_for(&second)]);
    let custody = verify_companions(&first, Some(&pinned)).expect("pinned");
    assert_eq!(custody.len(), 1);
    custody.recheck().expect("unchanged");
    // Keep the original alive so the replacement must have a distinct file ID.
    std::fs::rename(&second, dir.path().join("original.gguf")).expect("move original");
    std::fs::write(&second, split_file(1, None, "per_layer_token_embd.weight")).expect("replace");
    assert!(
        custody.recheck().is_err(),
        "a replaced file must fail the recheck"
    );
}

#[test]
fn wrong_digest_size_or_name_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let (first, second) = two_files(dir.path());
    let mut wrong = shard_for(&second);
    wrong.sha256 = "f".repeat(64);
    assert!(
        verify_companions(&first, Some(&manifest(vec![wrong]))).is_err(),
        "digest"
    );
    let mut short = shard_for(&second);
    short.size_bytes -= 1;
    assert!(
        verify_companions(&first, Some(&manifest(vec![short]))).is_err(),
        "size"
    );
    let mut renamed = shard_for(&second);
    renamed.file = "other-00002-of-00002.gguf".into();
    assert!(
        verify_companions(&first, Some(&manifest(vec![renamed]))).is_err(),
        "name"
    );
    assert!(
        verify_companions(&first, Some(&manifest(vec![]))).is_err(),
        "unpinned"
    );
}

#[test]
fn a_missing_split_file_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let (first, second) = two_files(dir.path());
    let pinned = manifest(vec![shard_for(&second)]);
    std::fs::remove_file(&second).expect("remove");
    assert!(verify_companions(&first, Some(&pinned)).is_err());
}

#[test]
fn logical_size_counts_every_file() {
    let dir = tempfile::tempdir().expect("dir");
    let (first, second) = two_files(dir.path());
    let len = |p: &Path| std::fs::metadata(p).expect("stat").len();
    assert_eq!(
        logical_size(&first).expect("size"),
        len(&first) + len(&second)
    );
    let other = dir.path().join("model.onnx");
    std::fs::write(&other, b"not gguf").expect("write");
    assert_eq!(logical_size(&other).expect("size"), 8);
}

#[test]
fn shard_entries_are_validated_and_totalled() {
    let mut pinned = manifest(vec![ShardManifest {
        file: "q-00002-of-00002.gguf".into(),
        sha256: "a".repeat(64),
        size_bytes: 10,
    }]);
    pinned.sha256 = "b".repeat(64);
    pinned.validate().expect("valid");
    assert_eq!(pinned.total_size_bytes(), Some(11));
    for bad in ["../x.gguf", "dir/x.gguf", "x.bin", ""] {
        pinned.shards[0].file = bad.into();
        assert!(pinned.validate().is_err(), "{bad}");
    }
}

#[test]
fn single_file_tensor_directories_are_left_to_llama_cpp() {
    let dir = tempfile::tempdir().expect("dir");
    let stub = dir.path().join("stub.gguf");
    std::fs::write(&stub, b"GGUF").expect("stub");
    assert!(verify_companions(&stub, None).expect("short").is_empty());
    let vocab_only = dir.path().join("vocab.gguf");
    std::fs::write(&vocab_only, Synth::new().build()).expect("vocab");
    assert!(verify_companions(&vocab_only, None)
        .expect("no tensors")
        .is_empty());
    assert_eq!(
        logical_size(&vocab_only).expect("size"),
        std::fs::metadata(&vocab_only).unwrap().len()
    );
}

#[test]
fn shards_are_refused_for_other_architectures() {
    let mut onnx = manifest(vec![ShardManifest {
        file: "q-00002-of-00002.gguf".into(),
        sha256: "a".repeat(64),
        size_bytes: 10,
    }]);
    onnx.sha256 = "b".repeat(64);
    onnx.architecture = ModelArchitecture::Onnx;
    assert!(onnx.validate().is_err());
}
