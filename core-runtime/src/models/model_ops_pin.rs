//! Operator artifact-set pin for IPC loads and switch targets (#50).
//!
//! A load (or a switch target) may name a pinned inventory: a
//! `base_path`-relative manifest under `models/` or `tokenizers/` plus the
//! SHA-256 of its exact bytes. The manifest is read with the loader's path
//! confinement, a no-follow open and `MAX_ARTIFACT_MANIFEST_BYTES`; its
//! digest is checked before the backend loads anything, and after the
//! canonical load the set is bound to the recorded source
//! ([`ModelSource::bind_artifact_set`]). Any refusal refuses the load: the
//! prepared model is dropped before registration, releasing its budget.
//! The binding then travels with the recorded source into recovery.

use std::io::Read;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::{ModelOpError, PreparedModel};
use crate::engine::Model;
use crate::memory::ResourceLimits;
use crate::models::artifact_set::MAX_ARTIFACT_MANIFEST_BYTES;
use crate::models::integrity::open_nofollow;
use crate::models::lifecycle::{ArtifactSetBinding, ModelSource};
use crate::models::load_cause::Caused;
use crate::models::loader::ModelLoader;
use crate::models::transition::{Preparer, TargetFacts};

/// An operator-supplied artifact-set pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPin {
    /// `base_path`-relative path of the pinned inventory.
    pub manifest_path: String,
    /// SHA-256 of the exact manifest bytes (64 lowercase hex).
    pub sha256: String,
}

fn pin_err(message: impl Into<String>) -> ModelOpError {
    ModelOpError::Backend(message.into())
}

/// The manifest bytes at `relative`: confined like a model path, opened
/// without following links, at most `MAX_ARTIFACT_MANIFEST_BYTES`.
fn read_pinned_manifest(loader: &ModelLoader, relative: &str) -> Result<Vec<u8>, ModelOpError> {
    let validated = loader.validate_path(relative)?;
    let unreadable = |e: String| pin_err(format!("artifact manifest unreadable: {e}"));
    let file = open_nofollow(validated.as_path()).map_err(|e| unreadable(e.to_string()))?;
    let limit = u64::try_from(MAX_ARTIFACT_MANIFEST_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| unreadable(e.to_string()))?;
    if bytes.len() > MAX_ARTIFACT_MANIFEST_BYTES {
        return Err(pin_err("artifact manifest exceeds byte limit"));
    }
    Ok(bytes)
}

/// The pinned manifest bytes, refused unless their digest is the pin.
fn read_checked(loader: &ModelLoader, pin: &ArtifactPin) -> Result<Vec<u8>, ModelOpError> {
    let bytes = read_pinned_manifest(loader, &pin.manifest_path)?;
    if hex::encode(Sha256::digest(&bytes)) != pin.sha256 {
        return Err(pin_err(
            "artifact manifest digest does not match the pinned artifact_set_sha256",
        ));
    }
    Ok(bytes)
}

/// Binds `pin` to the load of exactly `target_path`; every other path (a
/// switch rollback reload, say) passes through to `inner` unchanged.
struct PinnedPreparer {
    inner: Arc<dyn Preparer>,
    loader: Arc<ModelLoader>,
    target_path: String,
    pin: ArtifactPin,
}

impl Preparer for PinnedPreparer {
    /// A switch checks the manifest pin before the source is unloaded.
    fn preflight(&self, relative_path: &str) -> Result<TargetFacts, ModelOpError> {
        let facts = self.inner.preflight(relative_path)?;
        if relative_path == self.target_path {
            read_checked(&self.loader, &self.pin)?;
        }
        Ok(facts)
    }

    fn prepare_sourced(
        &self,
        relative_path: &str,
        model_id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        self.prepare_sourced_caused(relative_path, model_id, limits, expected_sha256)
            .map_err(|failed| failed.error)
    }

    /// The inner preparer's category passes through; a pin refusal has none.
    fn prepare_sourced_caused(
        &self,
        relative_path: &str,
        model_id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
        let inner = |id| {
            self.inner
                .prepare_sourced_caused(relative_path, id, limits, expected_sha256)
        };
        if relative_path != self.target_path {
            return inner(model_id);
        }
        // One read: the digest-checked bytes are exactly the bytes bound.
        let manifest = read_checked(&self.loader, &self.pin)?;
        let (prepared, mut source) = inner(model_id)?;
        source
            .bind_artifact_set(&self.loader, &manifest, &self.pin.sha256)
            .map_err(|e| pin_err(format!("artifact set not bound; not loaded: {e}")))?;
        Ok((prepared, source))
    }

    fn verify_ready(&self, model: &Arc<dyn Model>) -> Result<(), String> {
        self.inner.verify_ready(model)
    }

    fn rebind_artifact_set(
        &self,
        source: &mut ModelSource,
        binding: &ArtifactSetBinding,
    ) -> Result<(), String> {
        self.inner.rebind_artifact_set(source, binding)
    }
}

/// `inner` itself without a pin; otherwise a preparer that binds `pin` to
/// the load of `target_path` and refuses that load if binding fails.
pub(crate) fn pinned_preparer(
    inner: Arc<dyn Preparer>,
    loader: Arc<ModelLoader>,
    target_path: &str,
    pin: Option<ArtifactPin>,
) -> Arc<dyn Preparer> {
    match pin {
        None => inner,
        Some(pin) => Arc::new(PinnedPreparer {
            inner,
            loader,
            target_path: target_path.to_string(),
            pin,
        }),
    }
}

#[cfg(test)]
#[path = "model_ops_pin_tests.rs"]
mod tests;
