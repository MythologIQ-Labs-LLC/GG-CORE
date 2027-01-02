//! Carry the exact evidence inventory into an adaptive switch (#50).
//! Only the target is pinned; the coordinator's recovery path is unchanged.

use std::sync::Arc;

use super::AdaptiveContext;
use crate::engine::Model;
use crate::memory::ResourceLimits;
use crate::models::lifecycle::{ArtifactSetBinding, ModelBackend, ModelSource};
use crate::models::load_cause::Caused;
use crate::models::model_ops::{ModelOpError, PreparedModel};
use crate::models::transition::{Preparer, TargetFacts};

/// No boot-verified inventory, no adaptive attempt. Keep the manifest bytes
/// from policy loading rather than reopening an operator-controlled pin.
pub(super) fn for_target(ctx: &AdaptiveContext, index: usize) -> Option<Arc<dyn Preparer>> {
    let tier = ctx.loaded.policy.tiers.get(index)?;
    let binding = ctx.loaded.tier_sets.get(index)?.as_ref()?.clone();
    Some(Arc::new(TargetCustody {
        inner: Arc::clone(&ctx.preparer),
        source: ModelSource {
            relative_path: tier.path.clone(),
            sha256: tier.sha256.clone(),
            backend: ModelBackend::Gguf,
            artifact_set: None,
        },
        binding,
    }))
}

struct TargetCustody {
    inner: Arc<dyn Preparer>,
    source: ModelSource,
    binding: ArtifactSetBinding,
}

impl TargetCustody {
    fn verify(&self, source: &mut ModelSource) -> Result<(), ModelOpError> {
        let refusal = || ModelOpError::Backend("adaptive target inventory not verified".into());
        if source.relative_path != self.source.relative_path
            || source.sha256 != self.source.sha256
            || source.backend != self.source.backend
        {
            return Err(refusal());
        }
        source.artifact_set = None;
        self.inner
            .rebind_artifact_set(source, &self.binding)
            .map_err(|_| refusal())?;
        if source.artifact_set.as_ref() != Some(&self.binding) {
            return Err(refusal());
        }
        Ok(())
    }
}

impl Preparer for TargetCustody {
    fn preflight(&self, path: &str) -> Result<TargetFacts, ModelOpError> {
        let facts = self.inner.preflight(path)?;
        if path == self.source.relative_path {
            // Refuse a change already present before the resident is drained.
            self.verify(&mut self.source.clone())?;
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
        self.prepare_sourced_caused(path, id, limits, expected_sha256)
            .map_err(|failed| failed.error)
    }

    fn prepare_sourced_caused(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
        let (prepared, mut source) =
            self.inner
                .prepare_sourced_caused(path, id, limits, expected_sha256)?;
        if path == self.source.relative_path {
            // A change during drain/load must not register B. Dropping its
            // preparation returns the budget; the coordinator restores A.
            self.verify(&mut source)?;
        }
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
