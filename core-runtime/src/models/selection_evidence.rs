//! Immutable, digest-pinned selection evidence catalog (#50).
//!
//! A catalog is an offline artifact, not a source of execution authority.
//! Only a separately trusted operator pin establishes which bytes were
//! approved. The caller must independently establish all lookup identities;
//! matching a file name or a model id is insufficient.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::backend_capabilities::{BackendKind, ExecutionTarget, InferenceTask};

pub const MAX_CATALOG_BYTES: usize = 1_048_576;
const MAX_RECORDS: usize = 1024;
const SCHEMA_VERSION: u16 = 1;

/// Exact evidence applicability. Digests cover canonical, independently
/// established manifests, not labels chosen by an inference caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceKey {
    /// Model weights AND all serving assets (tokenizer, labels, templates).
    pub artifact_set_sha256: String,
    /// Exact shipped runtime executable and native dependency identity.
    pub runtime_sha256: String,
    /// Hardware, drivers, OS and relevant runtime configuration.
    pub environment_sha256: String,
    /// Task rubric, input/context limits, concurrency and execution mode.
    pub workload_sha256: String,
    pub backend: BackendKind,
    pub task: InferenceTask,
    pub target: ExecutionTarget,
}

impl EvidenceKey {
    fn is_valid(&self) -> bool {
        [
            &self.artifact_set_sha256,
            &self.runtime_sha256,
            &self.environment_sha256,
            &self.workload_sha256,
        ]
        .into_iter()
        .all(|value| valid_digest(value))
    }
}

/// Measurements from one approved qualification receipt. These are not
/// runtime residency, readiness, free memory or backend-byte custody facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRecord {
    pub key: EvidenceKey,
    pub receipt_sha256: String,
    pub quality_bps: u16,
    pub p95_inference_ms: u64,
    pub p95_cold_load_ms: Option<u64>,
    pub resident_memory_bytes: u64,
    pub working_memory_bytes: u64,
    pub streaming_supported: bool,
}

impl EvidenceRecord {
    fn is_valid(&self) -> bool {
        self.key.is_valid()
            && valid_digest(&self.receipt_sha256)
            && self.quality_bps <= 10_000
            && self.p95_inference_ms > 0
            && self.p95_cold_load_ms != Some(0)
            && self
                .p95_inference_ms
                .checked_add(self.p95_cold_load_ms.unwrap_or(0))
                .is_some()
            && self.resident_memory_bytes > 0
            && self.working_memory_bytes > 0
            && self
                .resident_memory_bytes
                .checked_add(self.working_memory_bytes)
                .is_some()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogWire {
    schema_version: u16,
    records: Vec<EvidenceRecord>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CatalogError {
    #[error("invalid expected catalog SHA-256")]
    InvalidPin,
    #[error("catalog exceeds byte limit")]
    TooLarge,
    #[error("catalog digest does not match the trusted pin")]
    DigestMismatch,
    #[error("invalid catalog JSON")]
    InvalidJson,
    #[error("unsupported catalog schema")]
    UnsupportedSchema,
    #[error("catalog record count outside allowed range")]
    InvalidCount,
    #[error("invalid evidence record")]
    InvalidRecord,
    #[error("duplicate evidence applicability key")]
    DuplicateKey,
}

/// Validated catalog with no mutation, file-system, IPC, or inference API.
/// The pin must come from a trusted approval channel independent of bytes.
#[derive(Debug)]
pub struct EvidenceCatalog {
    records: Vec<EvidenceRecord>,
}

impl EvidenceCatalog {
    pub fn from_pinned_bytes(bytes: &[u8], expected_sha256: &str) -> Result<Self, CatalogError> {
        if !valid_digest(expected_sha256) {
            return Err(CatalogError::InvalidPin);
        }
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err(CatalogError::TooLarge);
        }
        if hex::encode(Sha256::digest(bytes)) != expected_sha256 {
            return Err(CatalogError::DigestMismatch);
        }
        let wire: CatalogWire =
            serde_json::from_slice(bytes).map_err(|_| CatalogError::InvalidJson)?;
        if wire.schema_version != SCHEMA_VERSION {
            return Err(CatalogError::UnsupportedSchema);
        }
        if wire.records.is_empty() || wire.records.len() > MAX_RECORDS {
            return Err(CatalogError::InvalidCount);
        }
        for (index, record) in wire.records.iter().enumerate() {
            if !record.is_valid() {
                return Err(CatalogError::InvalidRecord);
            }
            if wire.records[..index]
                .iter()
                .any(|previous| previous.key == record.key)
            {
                return Err(CatalogError::DuplicateKey);
            }
        }
        Ok(Self {
            records: wire.records,
        })
    }

    /// Match a separately verified workload descriptor as well as the exact
    /// evidence key. This only checks offline applicability, not live input.
    pub fn lookup_for_workload(
        &self,
        key: &EvidenceKey,
        workload: &super::selection_workload::PinnedWorkload,
    ) -> Option<&EvidenceRecord> {
        if key.workload_sha256 != workload.sha256() || key.task != workload.task() {
            return None;
        }
        self.lookup(key)
    }

    /// No partial match, automatic fallback or cross-environment inheritance.
    pub fn lookup(&self, key: &EvidenceKey) -> Option<&EvidenceRecord> {
        self.records.iter().find(|record| &record.key == key)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

pub(super) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
#[path = "selection_evidence_tests.rs"]
mod tests;
