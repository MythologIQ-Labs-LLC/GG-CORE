//! Loading an adaptive policy and its pinned inputs (sidecar of
//! `adaptive_policy.rs`). Every input is read through the no-follow custody
//! open with a byte bound, checked against its pin, and parsed strictly.
//! A tier's artifact-set inventory is verified at load with the daemon's
//! own loader and must name exactly that tier's path and digest.

use std::io::Read;
use std::path::Path;

use super::{AdaptivePolicyError, AdaptiveSelectionPolicy, ADAPTIVE_POLICY_ENV, MAX_POLICY_BYTES};
use crate::models::artifact_set::MAX_ARTIFACT_MANIFEST_BYTES;
use crate::models::integrity::open_nofollow;
use crate::models::lifecycle::{ArtifactSetBinding, ModelBackend, ModelSource};
use crate::models::selection_evidence::{EvidenceCatalog, MAX_CATALOG_BYTES};
use crate::models::selection_workload::{PinnedWorkload, MAX_WORKLOAD_BYTES};
use crate::models::ModelLoader;

/// A validated policy with its verified evidence catalog, workload and
/// per-tier artifact-set bindings (aligned with `policy.tiers`).
#[derive(Debug)]
pub struct LoadedAdaptivePolicy {
    pub(crate) policy: AdaptiveSelectionPolicy,
    pub(crate) catalog: EvidenceCatalog,
    pub(crate) workload: PinnedWorkload,
    pub(crate) tier_sets: Vec<Option<ArtifactSetBinding>>,
}

impl LoadedAdaptivePolicy {
    /// Assemble from bytes already read; `manifests` aligns with the tiers.
    pub fn from_parts(
        policy: AdaptiveSelectionPolicy,
        catalog: &[u8],
        workload: &[u8],
        manifests: &[Option<Vec<u8>>],
        loader: &ModelLoader,
    ) -> Result<Self, AdaptivePolicyError> {
        policy.validate().map_err(AdaptivePolicyError::Invalid)?;
        let catalog = EvidenceCatalog::from_pinned_bytes(catalog, &policy.evidence_catalog.sha256)
            .map_err(AdaptivePolicyError::Catalog)?;
        let workload = PinnedWorkload::from_pinned_bytes(workload, &policy.workload.sha256)
            .map_err(AdaptivePolicyError::Workload)?;
        if workload.task() != policy.task || manifests.len() != policy.tiers.len() {
            return Err(AdaptivePolicyError::Invalid(
                "workload task or manifest count does not match the policy",
            ));
        }
        let mut tier_sets = Vec::with_capacity(manifests.len());
        for (index, manifest) in manifests.iter().enumerate() {
            tier_sets.push(tier_set(&policy, index, manifest.as_deref(), loader)?);
        }
        Ok(Self {
            policy,
            catalog,
            workload,
            tier_sets,
        })
    }

    pub fn policy(&self) -> &AdaptiveSelectionPolicy {
        &self.policy
    }
}

/// Verify tier `index`'s path with the loader and bind its inventory.
fn tier_set(
    policy: &AdaptiveSelectionPolicy,
    index: usize,
    manifest: Option<&[u8]>,
    loader: &ModelLoader,
) -> Result<Option<ArtifactSetBinding>, AdaptivePolicyError> {
    let tier = &policy.tiers[index];
    loader
        .validate_path(&tier.path)
        .map_err(|_| AdaptivePolicyError::TierPath(index))?;
    let (Some(bytes), Some(pin)) = (manifest, tier.artifact_manifest.as_ref()) else {
        return Ok(None);
    };
    let mut source = ModelSource {
        relative_path: tier.path.clone(),
        sha256: tier.sha256.clone(),
        backend: ModelBackend::Gguf,
        artifact_set: None,
    };
    source
        .bind_artifact_set(loader, bytes, &pin.sha256)
        .map_err(|e| AdaptivePolicyError::TierArtifactSet(index, e))?;
    Ok(source.artifact_set)
}

/// Load the policy named by `GG_CORE_ADAPTIVE_POLICY`; unset means off.
pub fn load_adaptive_policy_from_env(
    loader: &ModelLoader,
) -> Result<Option<LoadedAdaptivePolicy>, AdaptivePolicyError> {
    match std::env::var_os(ADAPTIVE_POLICY_ENV) {
        None => Ok(None),
        Some(path) => load_adaptive_policy(Path::new(&path), loader).map(Some),
    }
}

/// Read and verify the policy file and every pinned input it names.
pub fn load_adaptive_policy(
    path: &Path,
    loader: &ModelLoader,
) -> Result<LoadedAdaptivePolicy, AdaptivePolicyError> {
    let policy = AdaptiveSelectionPolicy::from_json(&read_bounded(path, MAX_POLICY_BYTES)?)?;
    let catalog = read_bounded(Path::new(&policy.evidence_catalog.path), MAX_CATALOG_BYTES)?;
    let workload = read_bounded(Path::new(&policy.workload.path), MAX_WORKLOAD_BYTES)?;
    let mut manifests = Vec::with_capacity(policy.tiers.len());
    for tier in &policy.tiers {
        let bytes = match &tier.artifact_manifest {
            Some(m) => Some(read_bounded(
                Path::new(&m.path),
                MAX_ARTIFACT_MANIFEST_BYTES,
            )?),
            None => None,
        };
        manifests.push(bytes);
    }
    LoadedAdaptivePolicy::from_parts(policy, &catalog, &workload, &manifests, loader)
}

/// At most `max` bytes of a regular, non-link file; larger is refused.
fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, AdaptivePolicyError> {
    let file = open_nofollow(path).map_err(|e| AdaptivePolicyError::Read(e.to_string()))?;
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| AdaptivePolicyError::Read(e.to_string()))?;
    if bytes.len() > max {
        return Err(AdaptivePolicyError::TooLarge);
    }
    Ok(bytes)
}
