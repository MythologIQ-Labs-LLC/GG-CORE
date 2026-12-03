//! Optional operator artifact-set pin on `model_load_request` and
//! `model_switch_request` (additive, #50).
//!
//! `artifact_manifest` is the `base_path`-relative path of a pinned
//! inventory (under `models/` or `tokenizers/`); `artifact_set_sha256` is
//! the SHA-256 of its exact bytes. Both or neither. Absent from older
//! clients, so an old request parses unchanged and binds nothing; when
//! present, the daemon refuses the load unless the set verifies and binds
//! to exactly the loaded weights.

use super::protocol_model_types::ModelLoadRequest;
use super::protocol_switch_types::ModelSwitchRequest;
use crate::models::model_ops::ArtifactPin;

/// Longest accepted manifest path (the same bound as a switch target path).
pub const MAX_ARTIFACT_MANIFEST_PATH_BYTES: usize = 4096;

fn lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The pin named by the two optional wire fields, refusing a half pin, an
/// empty or oversized path, a NUL byte or a digest that is not 64
/// lowercase hex characters.
pub fn artifact_pin(
    manifest: Option<&str>,
    sha256: Option<&str>,
) -> Result<Option<ArtifactPin>, &'static str> {
    let (manifest, sha256) = match (manifest, sha256) {
        (None, None) => return Ok(None),
        (Some(m), Some(s)) => (m, s),
        _ => return Err("artifact_manifest and artifact_set_sha256 must be given together"),
    };
    if manifest.is_empty()
        || manifest.len() > MAX_ARTIFACT_MANIFEST_PATH_BYTES
        || manifest.contains('\0')
    {
        return Err("artifact_manifest must be a non-empty base-path-relative path");
    }
    if !lowercase_sha256(sha256) {
        return Err("artifact_set_sha256 must be 64 lowercase hex characters");
    }
    Ok(Some(ArtifactPin {
        manifest_path: manifest.to_string(),
        sha256: sha256.to_string(),
    }))
}

impl ModelLoadRequest {
    /// The validated artifact-set pin of this load, if any.
    pub fn artifact_pin(&self) -> Result<Option<ArtifactPin>, &'static str> {
        artifact_pin(
            self.artifact_manifest.as_deref(),
            self.artifact_set_sha256.as_deref(),
        )
    }
}

impl ModelSwitchRequest {
    /// This request with an artifact-set pin on its target.
    pub fn with_artifact_pin(mut self, manifest: String, sha256: String) -> Self {
        self.artifact_manifest = Some(manifest);
        self.artifact_set_sha256 = Some(sha256);
        self
    }

    /// The validated artifact-set pin of the switch target, if any.
    pub fn artifact_pin(&self) -> Result<Option<ArtifactPin>, &'static str> {
        artifact_pin(
            self.artifact_manifest.as_deref(),
            self.artifact_set_sha256.as_deref(),
        )
    }
}

#[cfg(test)]
#[path = "protocol_artifact_pin_tests.rs"]
mod tests;
