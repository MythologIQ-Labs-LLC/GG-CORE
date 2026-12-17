//! One logical model from a numbered multi-file ("split") GGUF.
//!
//! llama.cpp's `llama_model_load_from_file`, given the first file of a split
//! model, derives every other file name itself (`llama_split_prefix` and
//! `llama_split_path`: `<prefix>-%05d-of-%05d.gguf` in the same directory),
//! requires each file's `split.no` to match its position, and requires the
//! union of their tensors to equal `split.tensors.count` (`llama-model-loader.cpp`).
//! This module applies the same naming rule so GG-CORE accounts for, and takes
//! custody of, exactly the files the backend will open. It is stricter than
//! upstream: every file must also repeat the same `split.count`, a tensor name
//! may appear in only one file, and at most [`MAX_SPLITS`] files are accepted.
//! Unnumbered extra shards (`llama_model_load_from_splits`) are never used.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::gguf_dir::{self, SplitMeta, TensorExtent};

/// Upper bound on the number of files of one logical model.
pub(crate) const MAX_SPLITS: u16 = 256;

/// The paths llama.cpp opens for a model whose first file is `first`.
pub(crate) fn split_paths(first: &Path, count: u16) -> Result<Vec<PathBuf>, String> {
    if count <= 1 {
        return Ok(vec![first.to_path_buf()]);
    }
    if count > MAX_SPLITS {
        return Err(format!(
            "split GGUF declares {count} files; at most {MAX_SPLITS} are accepted"
        ));
    }
    let name = first
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("split GGUF file name is not UTF-8")?;
    let postfix = format!("-{:05}-of-{count:05}.gguf", 1);
    let prefix = name
        .strip_suffix(&postfix)
        .filter(|prefix| !prefix.is_empty())
        .ok_or_else(|| {
            format!("a split GGUF model must be loaded from its first file, <name>{postfix}")
        })?;
    Ok((1..=count)
        .map(|no| first.with_file_name(format!("{prefix}-{no:05}-of-{count:05}.gguf")))
        .collect())
}

/// Every file of the logical model whose first file is `first` (header only;
/// the other files are not opened).
pub(crate) fn model_files(first: &Path) -> Result<Vec<PathBuf>, String> {
    let (split, _) = gguf_dir::read_file(first)?;
    first_file_rule(split)?;
    split_paths(first, split.count)
}

/// The first file of a split model is `split.no == 0` and declares the total
/// tensor count; a single-file model has no other split index.
fn first_file_rule(split: SplitMeta) -> Result<(), String> {
    let single = split.count == 1 && matches!(split.no, None | Some(0));
    let first = split.count > 1 && split.no == Some(0) && split.tensors.is_some_and(|n| n > 0);
    if single || first {
        return Ok(());
    }
    Err("a split GGUF model must be loaded from split 0, which declares split.tensors.count".into())
}

/// Upper-bound extents of every tensor of the logical model, all files.
pub(crate) fn read_model_extents(first: &Path) -> Result<Vec<TensorExtent>, String> {
    let (split, mut all) = gguf_dir::read_file(first)?;
    first_file_rule(split)?;
    if split.count == 1 {
        return Ok(all);
    }
    for (index, path) in split_paths(first, split.count)?.iter().enumerate().skip(1) {
        let (meta, extents) =
            gguf_dir::read_file(path).map_err(|e| format!("split file {}: {e}", index + 1))?;
        if meta.count != split.count || meta.no != u16::try_from(index).ok() {
            return Err(format!(
                "split file {} has the wrong split.no or split.count",
                index + 1
            ));
        }
        all.extend(extents);
    }
    assemble(all, split.tensors)
}

/// The union is complete only if no tensor repeats and the count matches.
fn assemble(all: Vec<TensorExtent>, declared: Option<i32>) -> Result<Vec<TensorExtent>, String> {
    let mut names = HashSet::new();
    if !all.iter().all(|tensor| names.insert(tensor.name.as_str())) {
        return Err("a tensor appears in more than one split file".into());
    }
    if declared.and_then(|n| usize::try_from(n).ok()) != Some(all.len()) {
        return Err(format!(
            "split GGUF is incomplete: {} tensors found, split.tensors.count declares {declared:?}",
            all.len()
        ));
    }
    Ok(all)
}

#[cfg(test)]
#[path = "offload_gguf_split_tests.rs"]
mod tests;
