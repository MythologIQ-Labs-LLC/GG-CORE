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

use super::integrity::{check_identity_unchanged, hash_file, FileIdentity};
use super::manifest::{ModelManifest, ShardManifest};
use crate::engine::gguf::offload_projection::gguf_split;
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
    // Bytes that are not GGUF make llama.cpp open no other file (and fail
    // the load); the first file's own custody still covers them.
    let paths = if starts_with_gguf_magic(first) {
        companion_paths(first)?
    } else {
        Vec::new()
    };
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

/// Bytes of every file of the GGUF model at `first`; a non-GGUF file is
/// counted alone. Used for the pre-load host-memory reservation.
pub fn logical_size(first: &Path) -> Result<u64, InferenceError> {
    let own = std::fs::metadata(first)
        .map_err(|e| InferenceError::ModelError(format!("cannot stat model: {e}")))?
        .len();
    if !starts_with_gguf_magic(first) {
        return Ok(own);
    }
    companion_paths(first)?.iter().try_fold(own, |total, path| {
        let len = std::fs::metadata(path)
            .map_err(|e| refused(&format!("split file unavailable: {e}")))?
            .len();
        total
            .checked_add(len)
            .ok_or_else(|| refused("split model size overflow"))
    })
}

fn starts_with_gguf_magic(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut magic))
        .is_ok()
        && &magic == b"GGUF"
}

fn refused(reason: &str) -> InferenceError {
    InferenceError::ModelError(format!("split GGUF custody refused: {reason}"))
}

#[cfg(test)]
#[path = "split_custody_tests.rs"]
mod tests;
