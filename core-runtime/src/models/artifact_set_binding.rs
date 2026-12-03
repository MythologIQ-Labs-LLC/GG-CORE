//! Bind a verified artifact-set pin to the bytes an operator load used (#50).
//!
//! `ModelSource::artifact_set` may be set only from here: the pinned
//! inventory is verified with the daemon's own [`ModelLoader`] (the same
//! `base_path` confinement as the load), and its single weights entry must
//! name exactly the loaded relative path and the digest recorded at load.
//! Anything else leaves the field `None`. This binds inventory to recorded
//! source identity; like the source record it is not proof of the bytes a
//! backend later reopens, and a recovery reload does not inherit it.
//!
//! Called for an operator load or switch target that carries a pin
//! (`model_ops_pin.rs`, `artifact_manifest` + `artifact_set_sha256` on the
//! IPC request). Recovery re-verifies a binding the original source carried
//! (`CanonicalPreparer::rebind_artifact_set`).

#![cfg_attr(not(test), allow(dead_code))]

use super::{verify_inventory, ArtifactSetError, AssetRole, ModelLoader};
use std::sync::Arc;

use crate::models::lifecycle::{ArtifactSetBinding, ModelSource};

/// The manifest digest when `manifest_bytes` (pinned by `expected_sha256`)
/// verifies and its only weights entry is exactly `source`'s path + digest.
pub(crate) fn bind_artifact_set(
    loader: &ModelLoader,
    manifest_bytes: &[u8],
    expected_sha256: &str,
    source: &ModelSource,
) -> Result<String, ArtifactSetError> {
    let (digest, inventory) = verify_inventory(loader, manifest_bytes, expected_sha256)?;
    let mut weights = inventory
        .assets
        .iter()
        .filter(|asset| asset.role == AssetRole::Weights);
    let (Some(only), None) = (weights.next(), weights.next()) else {
        return Err(ArtifactSetError::WeightsNotBound);
    };
    if only.path != source.relative_path || only.sha256 != source.sha256 {
        return Err(ArtifactSetError::WeightsNotBound);
    }
    Ok(digest)
}

impl ModelSource {
    /// Record the pinned artifact set only when it binds to this source;
    /// on any refusal the field is cleared (fail closed), and the refusal is
    /// returned for the operator diagnostic.
    pub(crate) fn bind_artifact_set(
        &mut self,
        loader: &ModelLoader,
        manifest_bytes: &[u8],
        expected_sha256: &str,
    ) -> Result<(), ArtifactSetError> {
        let bound = bind_artifact_set(loader, manifest_bytes, expected_sha256, self);
        self.artifact_set = bound.as_ref().ok().map(|sha256| ArtifactSetBinding {
            sha256: sha256.clone(),
            manifest: Arc::from(manifest_bytes),
        });
        bound.map(|_| ())
    }
}

#[cfg(test)]
#[path = "artifact_set_binding_tests.rs"]
mod tests;
