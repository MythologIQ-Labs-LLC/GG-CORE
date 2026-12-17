//! Custody of every file of a split GGUF model (#289 Phase 1).
//!
//! llama.cpp opens the other files of a split model by name, next to the
//! first one (`offload_gguf_split.rs`). Before any backend runs, each of
//! those exact files must be pinned by the manifest (`ModelManifest::shards`)
//! and pass the same no-follow, regular-file open, size and SHA-256 check as
//! the first file; after the load, every path must still name the file
//! object that was hashed. A split model without a manifest, or whose
//! manifest pins different files, is refused. A single-file model is unchanged.

use std::path::{Path, PathBuf};

use super::integrity::{check_identity_unchanged, hash_file, open_nofollow, FileIdentity};
use super::manifest::{ModelManifest, ShardManifest};
use crate::engine::gguf::offload_projection::{gguf_dir, gguf_split};
use crate::engine::InferenceError;

/// Hashed identities of the files after the first one.
#[derive(Debug, Default)]
pub struct CompanionCustody {
    files: Vec<(PathBuf, FileIdentity)>,
}

impl CompanionCustody {
    /// Confirm every companion path still names the file that was hashed.
    pub fn recheck(&self) -> Result<(), InferenceError> {
        self.files
            .iter()
            .try_for_each(|(path, identity)| check_identity_unchanged(path, identity))
    }

    /// Number of companion files under custody.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the model is a single file.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// The files after the first of the GGUF model at `first` (header only).
pub fn companion_paths(first: &Path) -> Result<Vec<PathBuf>, InferenceError> {
    let files = gguf_split::model_files(first).map_err(|e| refused(&e))?;
    Ok(files.into_iter().skip(1).collect())
}

/// Verify every companion of `first` against `manifest`. Call only after the
/// first file itself passed custody.
pub fn verify_companions(
    first: &Path,
    manifest: Option<&ModelManifest>,
) -> Result<CompanionCustody, InferenceError> {
    let paths = declared_companions(first)?;
    let pinned = manifest.map_or(&[][..], |m| m.shards.as_slice());
    if paths.is_empty() && pinned.is_empty() {
        return Ok(CompanionCustody::default());
    }
    if manifest.is_none() {
        return Err(refused(
            "a split GGUF model requires a manifest pinning every file",
        ));
    }
    if paths.len() != pinned.len() {
        return Err(refused(
            "manifest shards do not match the model's split files",
        ));
    }
    let files = paths
        .into_iter()
        .zip(pinned)
        .map(|(path, shard)| verify_one(path, shard))
        .collect::<Result<_, _>>()?;
    Ok(CompanionCustody { files })
}

fn verify_one(
    path: PathBuf,
    shard: &ShardManifest,
) -> Result<(PathBuf, FileIdentity), InferenceError> {
    if path.file_name().and_then(|name| name.to_str()) != Some(shard.file.as_str()) {
        return Err(refused(
            "manifest shard order or names differ from the split file names",
        ));
    }
    let (digest, identity) = hash_file(&path)?;
    if identity.size_bytes() != shard.size_bytes || !digest.eq_ignore_ascii_case(&shard.sha256) {
        return Err(InferenceError::ModelError(format!(
            "split file {} does not match its pinned size and sha256",
            shard.file
        )));
    }
    Ok((path, identity))
}

/// Bytes of every file of the GGUF model at `first`. A nonregular entry
/// (left to dispatch custody to refuse) or non-GGUF bytes count alone.
/// Used for the pre-load host-memory reservation.
pub fn logical_size(first: &Path) -> Result<u64, InferenceError> {
    let stat = |path: &Path| {
        std::fs::metadata(path)
            .map(|m| m.len())
            .map_err(|e| refused(&format!("cannot stat model file: {e}")))
    };
    let own = stat(first)?;
    let regular = std::fs::symlink_metadata(first).is_ok_and(|m| m.is_file());
    if !regular {
        return Ok(own);
    }
    declared_companions(first)?
        .iter()
        .try_fold(own, |total, path| {
            total
                .checked_add(stat(path)?)
                .ok_or_else(|| refused("split model size overflow"))
        })
}

/// The other files llama.cpp will open for `first`. Reads only the header
/// and key/value section through a no-follow, regular-file handle (a FIFO
/// or link is refused without blocking); a split model is then fully
/// validated by `companion_paths`.
fn declared_companions(first: &Path) -> Result<Vec<PathBuf>, InferenceError> {
    let file = open_nofollow(first)?;
    let len = file
        .metadata()
        .map_err(|e| refused(&format!("cannot stat model file: {e}")))?
        .len();
    let reader = std::io::BufReader::new(file);
    match gguf_dir::read_split_meta(reader, len).map_err(|e| refused(&e))? {
        Some(split) if split.count > 1 || split.no.is_some_and(|no| no > 0) => {
            companion_paths(first)
        }
        _ => Ok(Vec::new()),
    }
}

fn refused(reason: &str) -> InferenceError {
    InferenceError::ModelError(format!("split GGUF custody refused: {reason}"))
}

#[cfg(test)]
#[path = "split_custody_tests.rs"]
mod tests;
