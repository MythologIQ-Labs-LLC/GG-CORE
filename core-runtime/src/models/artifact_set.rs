//! Offline verification of an independently approved serving asset inventory.
//!
//! The manifest pin is the artifact-set identity used by selection evidence.
//! This does not discover backend dependencies or prove the bytes that a
//! backend later opens. The operator must stage an immutable, complete tree.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::integrity::{open_nofollow, sha256_exact, SizedRead, StreamFault};
use super::selection_evidence::valid_digest;
use super::ModelLoader;

pub const MAX_ARTIFACT_MANIFEST_BYTES: usize = 1_048_576;
const MAX_ASSETS: usize = 256;
const SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AssetRole {
    Weights,
    Manifest,
    Tokenizer,
    Labels,
    ChatTemplate,
    ExternalTensor,
    OtherServingAsset,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    role: AssetRole,
    path: String,
    size_bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema_version: u16,
    assets: Vec<Asset>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArtifactSetError {
    #[error("invalid expected artifact-set SHA-256")]
    InvalidPin,
    #[error("artifact manifest exceeds byte limit")]
    ManifestTooLarge,
    #[error("artifact manifest digest does not match the trusted pin")]
    DigestMismatch,
    #[error("invalid artifact manifest JSON")]
    InvalidJson,
    #[error("unsupported artifact manifest schema")]
    UnsupportedSchema,
    #[error("invalid asset count or missing weights")]
    InvalidCount,
    #[error("invalid asset descriptor at index {0}")]
    InvalidAsset(usize),
    #[error("duplicate or case-aliased asset path at index {0}")]
    DuplicatePath(usize),
    #[error("asset unavailable or path refused at index {0}")]
    AssetUnavailable(usize),
    #[error("asset size mismatch at index {0}")]
    SizeMismatch(usize),
    #[error("asset digest mismatch at index {0}")]
    AssetDigestMismatch(usize),
    #[error("artifact set does not name exactly the loaded weights")]
    WeightsNotBound,
}

/// Verify every explicitly listed asset against one separately approved
/// manifest. The returned string is the SHA-256 of the exact manifest bytes.
/// It is NOT an execution permit, a live custody assertion or a statement
/// that an omitted dependency cannot be opened by a backend.
pub fn verify_artifact_set(
    loader: &ModelLoader,
    manifest_bytes: &[u8],
    expected_sha256: &str,
) -> Result<String, ArtifactSetError> {
    verify_inventory(loader, manifest_bytes, expected_sha256).map(|(digest, _)| digest)
}

/// [`verify_artifact_set`], also returning the verified inventory.
fn verify_inventory(
    loader: &ModelLoader,
    manifest_bytes: &[u8],
    expected_sha256: &str,
) -> Result<(String, Inventory), ArtifactSetError> {
    if !valid_digest(expected_sha256) {
        return Err(ArtifactSetError::InvalidPin);
    }
    if manifest_bytes.len() > MAX_ARTIFACT_MANIFEST_BYTES {
        return Err(ArtifactSetError::ManifestTooLarge);
    }
    let digest = hex::encode(Sha256::digest(manifest_bytes));
    if digest != expected_sha256 {
        return Err(ArtifactSetError::DigestMismatch);
    }
    let manifest: Inventory =
        serde_json::from_slice(manifest_bytes).map_err(|_| ArtifactSetError::InvalidJson)?;
    validate(&manifest)?;
    for (index, asset) in manifest.assets.iter().enumerate() {
        let path = loader
            .validate_path(&asset.path)
            .map_err(|_| ArtifactSetError::AssetUnavailable(index))?;
        verify_asset(path.as_path(), asset, index)?;
    }
    Ok((digest, manifest))
}

fn validate(manifest: &Inventory) -> Result<(), ArtifactSetError> {
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(ArtifactSetError::UnsupportedSchema);
    }
    if manifest.assets.is_empty()
        || manifest.assets.len() > MAX_ASSETS
        || !manifest
            .assets
            .iter()
            .any(|asset| asset.role == AssetRole::Weights)
    {
        return Err(ArtifactSetError::InvalidCount);
    }
    let mut paths = HashSet::new();
    for (index, asset) in manifest.assets.iter().enumerate() {
        if !portable_path(&asset.path)
            || !valid_digest(&asset.sha256)
            || asset.size_bytes == 0
            || asset.size_bytes == u64::MAX
        {
            return Err(ArtifactSetError::InvalidAsset(index));
        }
        if !paths.insert(asset.path.to_ascii_lowercase()) {
            return Err(ArtifactSetError::DuplicatePath(index));
        }
    }
    Ok(())
}

/// Restrict descriptors to portable relative names under the canonical model
/// and tokenizer roots. Reject traversal, alternate separators and Win32 aliases.
fn portable_path(path: &str) -> bool {
    if path.len() > 512 {
        return false;
    }
    let Some((root, rest)) = path.split_once('/') else {
        return false;
    };
    matches!(root, "models" | "tokenizers") && rest.split('/').all(portable_component)
}

fn portable_component(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 255
        || part.ends_with('.')
        || !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    if stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit()
    {
        return false;
    }
    true
}

fn verify_asset(path: &Path, asset: &Asset, index: usize) -> Result<(), ArtifactSetError> {
    let file = open_nofollow(path).map_err(|_| ArtifactSetError::AssetUnavailable(index))?;
    verify_stream(file, asset, index)
}

/// Hash exactly the declared size of an opened asset, refusing growth,
/// truncation or a length change between the size check and the end of
/// hashing, then compare the digest (test seam: any [`SizedRead`]).
fn verify_stream<R: SizedRead>(
    source: R,
    asset: &Asset,
    index: usize,
) -> Result<(), ArtifactSetError> {
    let digest = sha256_exact(source, asset.size_bytes).map_err(|fault| match fault {
        StreamFault::Unavailable => ArtifactSetError::AssetUnavailable(index),
        StreamFault::SizeChanged => ArtifactSetError::SizeMismatch(index),
    })?;
    if digest != asset.sha256 {
        return Err(ArtifactSetError::AssetDigestMismatch(index));
    }
    Ok(())
}

#[path = "artifact_set_binding.rs"]
mod binding;

#[cfg(test)]
#[path = "artifact_set_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "artifact_set_race_tests.rs"]
mod race_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "artifact_set_link_tests.rs"]
mod link_tests;
