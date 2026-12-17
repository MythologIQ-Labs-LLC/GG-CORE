//! Multi-file GGUF assembly over synthetic split files on disk.

use std::path::{Path, PathBuf};

use super::super::gguf_dir::tests::Synth;
use super::*;

const U16: u32 = 2;
const I32: u32 = 5;

fn shard(no: u16, count: u16, tensors: Option<i32>, names: &[&str]) -> Vec<u8> {
    let mut synth = Synth::new()
        .kv_raw("split.no", U16, &no.to_le_bytes())
        .kv_raw("split.count", U16, &count.to_le_bytes());
    if let Some(total) = tensors {
        synth = synth.kv_raw("split.tensors.count", I32, &total.to_le_bytes());
    }
    names
        .iter()
        .fold(synth, |s, name| s.tensor(name, 40))
        .build()
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write shard");
    path
}

/// A valid three-file model; returns the first file.
fn three_files(dir: &Path) -> PathBuf {
    write(
        dir,
        "m-00002-of-00003.gguf",
        &shard(1, 3, None, &["blk.1.w"]),
    );
    write(
        dir,
        "m-00003-of-00003.gguf",
        &shard(2, 3, None, &["output.weight"]),
    );
    write(
        dir,
        "m-00001-of-00003.gguf",
        &shard(0, 3, Some(4), &["token_embd.weight", "blk.0.w"]),
    )
}

#[test]
fn split_paths_follow_the_upstream_naming_rule() {
    let first = Path::new("models").join("q-00001-of-00002.gguf");
    let paths = split_paths(&first, 2).expect("first file");
    assert_eq!(paths[0], first);
    assert_eq!(paths[1], Path::new("models").join("q-00002-of-00002.gguf"));
    assert_eq!(split_paths(&first, 1).expect("single"), vec![first.clone()]);
    for bad in [
        "q-00002-of-00002.gguf",
        "q-00001-of-00003.gguf",
        "-00001-of-00002.gguf",
        "q.gguf",
    ] {
        assert!(split_paths(Path::new(bad), 2).is_err(), "{bad}");
    }
    assert!(split_paths(Path::new("q-00001-of-00257.gguf"), 257).is_err());
}

#[test]
fn every_file_is_projected_as_one_model() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = three_files(dir.path());
    let extents = read_model_extents(&first).expect("complete split model");
    let mut names: Vec<_> = extents.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["blk.0.w", "blk.1.w", "output.weight", "token_embd.weight"]
    );
    assert!(extents.iter().all(|t| t.bytes == 64));
    assert_eq!(model_files(&first).expect("files").len(), 3);
}

#[test]
fn single_file_models_are_unchanged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = write(
        dir.path(),
        "plain.gguf",
        &Synth::new().tensor("a", 40).build(),
    );
    assert_eq!(
        read_model_extents(&path).expect("single"),
        gguf_dir::read_tensor_extents(&path).expect("single")
    );
    assert_eq!(model_files(&path).expect("files"), vec![path]);
}

#[test]
fn a_lone_split_file_is_still_refused_by_the_single_file_reader() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = three_files(dir.path());
    assert!(gguf_dir::read_tensor_extents(&first).is_err());
}

#[test]
fn missing_or_misnumbered_files_refuse() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = three_files(dir.path());
    std::fs::remove_file(dir.path().join("m-00003-of-00003.gguf")).expect("remove");
    assert!(read_model_extents(&first).is_err(), "missing split");
    write(
        dir.path(),
        "m-00003-of-00003.gguf",
        &shard(1, 3, None, &["output.weight"]),
    );
    assert!(read_model_extents(&first).is_err(), "wrong split.no");
    write(
        dir.path(),
        "m-00003-of-00003.gguf",
        &shard(2, 4, None, &["output.weight"]),
    );
    assert!(read_model_extents(&first).is_err(), "wrong split.count");
}

#[test]
fn incomplete_or_duplicated_tensor_sets_refuse() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = three_files(dir.path());
    write(
        dir.path(),
        "m-00003-of-00003.gguf",
        &shard(2, 3, None, &["blk.1.w"]),
    );
    assert!(read_model_extents(&first).is_err(), "duplicate tensor");
    write(
        dir.path(),
        "m-00003-of-00003.gguf",
        &shard(2, 3, None, &["out", "extra"]),
    );
    assert!(
        read_model_extents(&first).is_err(),
        "declared count differs"
    );
}

#[test]
fn only_the_first_file_with_a_declared_count_may_start_a_load() {
    let dir = tempfile::tempdir().expect("temp dir");
    three_files(dir.path());
    let second = dir.path().join("m-00002-of-00003.gguf");
    assert!(model_files(&second).is_err());
    let undeclared = write(
        dir.path(),
        "u-00001-of-00002.gguf",
        &shard(0, 2, None, &["a"]),
    );
    assert!(model_files(&undeclared).is_err());
    let renamed = write(dir.path(), "r.gguf", &shard(0, 2, Some(2), &["a"]));
    assert!(
        model_files(&renamed).is_err(),
        "split file without the numbered name"
    );
}

#[test]
fn split_keys_with_wrong_types_or_repeats_refuse() {
    let wrong = Synth::new()
        .kv_raw("split.tensors.count", 4, &1u32.to_le_bytes())
        .tensor("a", 32);
    assert!(gguf_dir::parse_file(&wrong.build()[..], wrong.build().len() as u64).is_err());
    let twice = Synth::new()
        .kv_raw("split.no", U16, &0u16.to_le_bytes())
        .kv_raw("split.no", U16, &0u16.to_le_bytes())
        .tensor("a", 32)
        .build();
    assert!(gguf_dir::parse_file(&twice[..], twice.len() as u64).is_err());
    let zero = Synth::new()
        .kv_raw("split.count", U16, &0u16.to_le_bytes())
        .tensor("a", 32)
        .build();
    assert!(gguf_dir::parse_file(&zero[..], zero.len() as u64).is_err());
}
