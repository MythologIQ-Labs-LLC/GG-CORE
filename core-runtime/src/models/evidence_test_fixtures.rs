//! Shared synthetic evidence fixtures (tests only). Every record is planner
//! input for model-free tests, NOT a real measurement or qualification.

use serde_json::json;
use sha2::{Digest, Sha256};

use super::selection_evidence::EvidenceCatalog;
use super::selection_workload::PinnedWorkload;

pub(crate) fn fill(c: char) -> String {
    c.to_string().repeat(64)
}

pub(crate) fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A pinned unary text-generation workload descriptor.
pub(crate) fn text_workload() -> PinnedWorkload {
    let bytes = serde_json::to_vec(&json!({
        "schema_version": 1, "task": "text_generation", "mode": "unary",
        "dataset_sha256": fill('1'), "rubric_sha256": fill('2'),
        "harness_sha256": fill('3'), "preprocessing_sha256": fill('4'),
        "execution_protocol_sha256": fill('5'),
        "max_input_bytes": 4096, "max_input_tokens": 1024,
        "concurrency": 1, "batch_size": 1, "context_tokens": 4096,
        "timeout_ms": 30000,
        "generation": { "max_tokens": 256, "temperature": 0.7, "top_p": 0.9, "top_k": 40 }
    }))
    .unwrap();
    PinnedWorkload::from_pinned_bytes(&bytes, &digest_of(&bytes)).unwrap()
}

/// One synthetic GGUF/CPU record for `workload`.
#[derive(Clone)]
pub(crate) struct RecordSpec {
    pub(crate) artifact_set: String,
    pub(crate) runtime: String,
    pub(crate) environment: String,
    pub(crate) quality_bps: u16,
    pub(crate) p95_inference_ms: u64,
    pub(crate) p95_cold_load_ms: u64,
    pub(crate) resident_bytes: u64,
    pub(crate) working_bytes: u64,
}

impl RecordSpec {
    pub(crate) fn new(artifact_set: char, quality_bps: u16, p95_ms: u64) -> Self {
        Self {
            artifact_set: fill(artifact_set),
            runtime: fill('b'),
            environment: fill('c'),
            quality_bps,
            p95_inference_ms: p95_ms,
            p95_cold_load_ms: 50,
            resident_bytes: 100,
            working_bytes: 10,
        }
    }
}

/// A pinned catalog of `records` for `workload`.
pub(crate) fn catalog(records: &[RecordSpec], workload: &PinnedWorkload) -> EvidenceCatalog {
    let records: Vec<_> = records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            json!({
                "key": {
                    "artifact_set_sha256": r.artifact_set,
                    "runtime_sha256": r.runtime,
                    "environment_sha256": r.environment,
                    "workload_sha256": workload.sha256(),
                    "backend": "gguf", "task": "text_generation", "target": "cpu"
                },
                "receipt_sha256": digest_of(format!("receipt {i}").as_bytes()),
                "quality_bps": r.quality_bps,
                "p95_inference_ms": r.p95_inference_ms,
                "p95_cold_load_ms": r.p95_cold_load_ms,
                "resident_memory_bytes": r.resident_bytes,
                "working_memory_bytes": r.working_bytes,
                "streaming_supported": true
            })
        })
        .collect();
    let bytes = serde_json::to_vec(&json!({ "schema_version": 1, "records": records })).unwrap();
    EvidenceCatalog::from_pinned_bytes(&bytes, &digest_of(&bytes)).unwrap()
}
