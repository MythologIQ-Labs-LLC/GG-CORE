//! Evidence lookup bound to the daemon's own live identities (#50).
//!
//! An `EvidenceRecord` applies only when the artifact set, runtime and
//! environment digests the daemon itself established all equal the record's
//! key. A missing identity (no bound artifact set, no boot-time runtime or
//! environment digest) means no evidence applies: there is no partial match.
//! The catalog schema needs no change: `EvidenceKey` already requires all
//! three digests (schema 1, `deny_unknown_fields`).

use super::backend_capabilities::{BackendKind, ExecutionTarget};
use super::environment_identity::cached_environment_sha256;
use super::runtime_identity::cached_runtime_sha256;
use super::selection_evidence::{EvidenceCatalog, EvidenceKey, EvidenceRecord};
use super::selection_workload::PinnedWorkload;

/// Identities the daemon established for one candidate; `None` = unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveIdentity<'a> {
    pub artifact_set_sha256: Option<&'a str>,
    pub runtime_sha256: Option<&'a str>,
    pub environment_sha256: Option<&'a str>,
}

impl<'a> LiveIdentity<'a> {
    /// This daemon's boot-time runtime and environment digests plus the
    /// candidate's verified artifact-set binding.
    pub fn daemon(artifact_set_sha256: Option<&'a str>) -> Self {
        Self {
            artifact_set_sha256,
            runtime_sha256: cached_runtime_sha256(),
            environment_sha256: cached_environment_sha256(),
        }
    }

    /// The exact key, or `None` when any identity is unknown.
    pub fn key(
        &self,
        workload: &PinnedWorkload,
        backend: BackendKind,
        target: ExecutionTarget,
    ) -> Option<EvidenceKey> {
        Some(EvidenceKey {
            artifact_set_sha256: self.artifact_set_sha256?.to_string(),
            runtime_sha256: self.runtime_sha256?.to_string(),
            environment_sha256: self.environment_sha256?.to_string(),
            workload_sha256: workload.sha256().to_string(),
            backend,
            task: workload.task(),
            target,
        })
    }
}

impl EvidenceCatalog {
    /// The record whose key equals every live identity, or `None`.
    pub fn lookup_live(
        &self,
        live: &LiveIdentity<'_>,
        workload: &PinnedWorkload,
        backend: BackendKind,
        target: ExecutionTarget,
    ) -> Option<&EvidenceRecord> {
        let key = live.key(workload, backend, target)?;
        self.lookup_for_workload(&key, workload)
    }
}

#[cfg(test)]
#[path = "selection_live_evidence_tests.rs"]
mod tests;
