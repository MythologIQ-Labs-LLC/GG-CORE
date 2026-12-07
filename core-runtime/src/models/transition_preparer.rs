//! The model-preparation seam of the cold-switch coordinator.
//!
//! [`CanonicalPreparer`] is the production path: the canonical loader
//! (`base_path` confinement, manifest and sha256, budget reservation before
//! backend allocation). Tests substitute fakes so every refusal, rollback and
//! recovery branch is exercised without native model files.

use std::sync::Arc;

use crate::engine::Model;
use crate::memory::ResourceLimits;
use crate::models::backend_dispatch::{plan_backend, BackendChoice};
use crate::models::integrity::{check_identity_unchanged, hash_file};
use crate::models::lifecycle::{ArtifactSetBinding, ModelBackend, ModelSource};
use crate::models::loader::ModelLoader;
use crate::models::model_ops::{prepare_model_with_spec, ModelOpError, PoolSpec, PreparedModel};

/// What a non-disruptive preflight learned about a target, without loading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TargetFacts {
    /// On-disk size: the budget reservation the canonical load will take.
    pub(crate) size_bytes: u64,
}

/// Validates and prepares models for the coordinator (blocking calls).
pub(crate) trait Preparer: Send + Sync + 'static {
    /// Non-disruptive target checks; pinned wrappers may verify inventory bytes.
    fn preflight(&self, relative_path: &str) -> Result<TargetFacts, ModelOpError>;

    /// Load through the canonical path and bind the result to its bytes.
    /// With `expected_sha256`, a file whose digest differs is refused before
    /// any backend reads it (rollback must never parse a substitute).
    fn prepare_sourced(
        &self,
        relative_path: &str,
        model_id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError>;

    /// Development-only registration check for a newly loaded model.
    /// Owner-approved #153 requires real task inference before reporting
    /// serving readiness; a passing check here never establishes that.
    fn verify_ready(&self, _model: &Arc<dyn Model>) -> Result<(), String> {
        Ok(())
    }

    /// Re-verify a pinned artifact set for a reloaded source (recovery).
    /// Without a loader nothing can be re-verified, so the default refuses
    /// and the caller leaves the source unbound (fail closed).
    fn rebind_artifact_set(
        &self,
        _source: &mut ModelSource,
        _binding: &ArtifactSetBinding,
    ) -> Result<(), String> {
        Err("artifact-set re-verification is unavailable for this preparer".into())
    }
}

/// The production preparer over the daemon's real loader.
pub(crate) struct CanonicalPreparer {
    pub(crate) loader: Arc<ModelLoader>,
    pub(crate) workers: usize,
}

impl Preparer for CanonicalPreparer {
    fn preflight(&self, relative_path: &str) -> Result<TargetFacts, ModelOpError> {
        let validated = self.loader.validate_path(relative_path)?;
        let metadata = self.loader.load_metadata(&validated)?;
        match plan_backend(validated.as_path()) {
            Ok(BackendChoice::Unsupported(_)) => {
                Err(ModelOpError::Backend("unsupported model backend".into()))
            }
            Ok(_) => Ok(TargetFacts {
                size_bytes: metadata.size_bytes,
            }),
            Err(e) => Err(ModelOpError::Backend(e.to_string())),
        }
    }

    /// Bind the load to its bytes (audit R1). A manifest model's digest is
    /// the manifest's: the canonical load verifies it before the backend
    /// reads the file and re-checks identity after, so it is not hashed
    /// twice. A manifest-free model is hashed here first, then loaded, then
    /// its identity re-checked. Residual limit (as for manifest models):
    /// identity is length plus file id, so a same-length in-place rewrite of
    /// a trusted `models/` file between hash and load is not detected.
    fn prepare_sourced(
        &self,
        relative_path: &str,
        model_id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        let validated = self.loader.validate_path(relative_path)?;
        let path = validated.as_path();
        let (backend, declared) = plan_source(path)?;
        let (sha256, identity) = match declared {
            Some(digest) => (digest.to_ascii_lowercase(), None),
            None => {
                let (digest, identity) = hash_file(path).map_err(backend_err)?;
                (digest, Some(identity))
            }
        };
        if expected_sha256.is_some_and(|want| !want.eq_ignore_ascii_case(&sha256)) {
            return Err(ModelOpError::Backend(SOURCE_CHANGED.into()));
        }
        // The single admitted load sequence (#226): B's prepared contexts
        // carry a `SlotAdmission` issued from B's own reservation, so its
        // registration passes `lifecycle_provenance::check` under limits.
        let spec = PoolSpec::daemon(self.workers);
        let prepared =
            prepare_model_with_spec(&self.loader, limits, relative_path, model_id, spec)?;
        if let Some(identity) = identity {
            check_identity_unchanged(path, &identity).map_err(backend_err)?;
        }
        let source = ModelSource {
            relative_path: relative_path.to_string(),
            sha256,
            backend,
            artifact_set: None,
        };
        Ok((prepared, source))
    }

    /// The same verification as the original binding, with the daemon's own
    /// loader, over the kept manifest bytes and the reloaded source.
    fn rebind_artifact_set(
        &self,
        source: &mut ModelSource,
        binding: &ArtifactSetBinding,
    ) -> Result<(), String> {
        source
            .bind_artifact_set(&self.loader, &binding.manifest, &binding.sha256)
            .map_err(|e| e.to_string())
    }
}

/// The plan that authorizes the digest also names the backend, so a
/// cross-backend switch (GGUF to ONNX and back) reports it truthfully:
/// the backend and the manifest's declared digest, if any.
fn plan_source(path: &std::path::Path) -> Result<(ModelBackend, Option<String>), ModelOpError> {
    let plan = plan_backend(path).map_err(backend_err)?;
    let backend = match plan {
        BackendChoice::Onnx(_) => ModelBackend::Onnx,
        _ => ModelBackend::Gguf,
    };
    let declared = match plan {
        BackendChoice::GgufManifest(m) | BackendChoice::Onnx(m) => Some(m.sha256),
        _ => None,
    };
    Ok((backend, declared))
}

/// Refusal text for a source file whose bytes no longer match its record.
pub(crate) const SOURCE_CHANGED: &str =
    "source file changed since it was loaded (sha256 mismatch); not loaded";

fn backend_err(e: crate::engine::InferenceError) -> ModelOpError {
    ModelOpError::Backend(e.to_string())
}

/// Adaptive targets use the exact boot-verified inventory, not a newly read
/// policy manifest. Verify before disruption and again before registration.
struct AdaptivePinnedPreparer {
    inner: Arc<dyn Preparer>,
    path: String,
    sha256: String,
    binding: ArtifactSetBinding,
}

impl AdaptivePinnedPreparer {
    fn verify(&self, source: &mut ModelSource) -> Result<(), ModelOpError> {
        if source.backend != ModelBackend::Gguf
            || source.relative_path != self.path
            || source.sha256 != self.sha256
        {
            return Err(ModelOpError::Backend(
                "adaptive target identity mismatch".into(),
            ));
        }
        self.inner
            .rebind_artifact_set(source, &self.binding)
            .map_err(ModelOpError::Backend)?;
        if source.artifact_set.as_ref() != Some(&self.binding) {
            return Err(ModelOpError::Backend(
                "adaptive target inventory mismatch".into(),
            ));
        }
        Ok(())
    }
}

impl Preparer for AdaptivePinnedPreparer {
    fn preflight(&self, path: &str) -> Result<TargetFacts, ModelOpError> {
        let facts = self.inner.preflight(path)?;
        if path == self.path {
            let mut expected = ModelSource {
                relative_path: self.path.clone(),
                sha256: self.sha256.clone(),
                backend: ModelBackend::Gguf,
                artifact_set: None,
            };
            self.verify(&mut expected)?;
        }
        Ok(facts)
    }

    fn prepare_sourced(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        if path != self.path {
            return self
                .inner
                .prepare_sourced(path, id, limits, expected_sha256);
        }
        if expected_sha256 != Some(self.sha256.as_str()) {
            return Err(ModelOpError::Backend(
                "adaptive target weights pin missing or mismatched".into(),
            ));
        }
        let (prepared, mut source) =
            self.inner
                .prepare_sourced(path, id, limits, expected_sha256)?;
        self.verify(&mut source)?;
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

pub(crate) fn adaptive_pinned_preparer(
    inner: Arc<dyn Preparer>,
    path: String,
    sha256: String,
    binding: ArtifactSetBinding,
) -> Arc<dyn Preparer> {
    Arc::new(AdaptivePinnedPreparer {
        inner,
        path,
        sha256,
        binding,
    })
}
