//! Manifest digest and size verification (split from `integrity.rs`,
//! Section 4 razor). The digest comparison is the one place a manifest load
//! is attributed [`LoadCause::DigestMismatch`](crate::models::load_cause).

use std::path::Path;

use super::{hash_file, FileIdentity};
use crate::engine::error::InferenceError;
use crate::models::load_cause::Caused;
use crate::models::manifest::ModelManifest;
use crate::telemetry::{log_security_event, SecurityEvent};

/// Verify the file's digest against the manifest's declared `sha256`.
/// Returns the identity of the hashed file for a post-load re-check.
pub fn verify_manifest_hash(
    model_path: &Path,
    manifest: &ModelManifest,
) -> Result<FileIdentity, InferenceError> {
    verify_manifest_hash_caused(model_path, manifest).map_err(|failed| failed.error)
}

/// [`verify_manifest_hash`] with its typed category: only the digest
/// comparison is a digest mismatch; a size or read failure is unattributed.
pub(crate) fn verify_manifest_hash_caused(
    model_path: &Path,
    manifest: &ModelManifest,
) -> Result<FileIdentity, Caused<InferenceError>> {
    let (actual, identity) = hash_file(model_path)?;
    // A pinned manifest attests both digest and declared on-disk length.
    // Matching the hash alone must not mark contradictory metadata valid:
    // consumers may rely on size_bytes for pre-admission and capacity plans.
    if identity.len != manifest.size_bytes {
        return Err(size_mismatch(model_path, manifest, identity.len).into());
    }
    if !actual.eq_ignore_ascii_case(&manifest.sha256) {
        let error = hash_mismatch(model_path, manifest, &actual);
        return Err(Caused::digest_mismatch(error));
    }
    Ok(identity)
}

fn hash_mismatch(model_path: &Path, manifest: &ModelManifest, actual: &str) -> InferenceError {
    log_security_event(
        SecurityEvent::ModelHashMismatch,
        "model file hash does not match its manifest",
        &[
            ("model_id", &manifest.model_id),
            ("path", &model_path.display().to_string()),
            ("declared", &manifest.sha256),
            ("actual", actual),
        ],
    );
    InferenceError::ModelError(format!(
        "model hash mismatch for '{}': manifest declares sha256 {} but the file hashes to {}",
        manifest.model_id, manifest.sha256, actual
    ))
}

fn size_mismatch(model_path: &Path, manifest: &ModelManifest, actual: u64) -> InferenceError {
    log_security_event(
        SecurityEvent::ModelHashMismatch,
        "model file size does not match its manifest",
        &[
            ("model_id", &manifest.model_id),
            ("path", &model_path.display().to_string()),
            ("declared_bytes", &manifest.size_bytes.to_string()),
            ("actual_bytes", &actual.to_string()),
        ],
    );
    InferenceError::ModelError(format!(
        "model size mismatch for '{}': manifest declares {} bytes but file has {}",
        manifest.model_id, manifest.size_bytes, actual
    ))
}
