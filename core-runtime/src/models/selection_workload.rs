//! Pinned workload applicability for offline model-selection evidence (#50).
//!
//! A reviewed descriptor identifies a benchmark workload, not a claim that
//! an arbitrary live request belongs to it. Raw prompts never enter this
//! schema; dataset, rubric, harness and preprocessing identities are digests.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::backend_capabilities::InferenceTask;
use super::selection_evidence::valid_digest;
use crate::engine::{InferenceParams, MAX_BATCH_SIZE, MAX_TEXT_BYTES};

pub const MAX_WORKLOAD_BYTES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RequestMode {
    Unary,
    Streaming,
    TypedSingle,
    TypedBatch,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generation {
    max_tokens: u32,
    temperature: f32,
    top_p: f32,
    top_k: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkloadWire {
    schema_version: u16,
    task: InferenceTask,
    mode: RequestMode,
    dataset_sha256: String,
    rubric_sha256: String,
    harness_sha256: String,
    preprocessing_sha256: String,
    /// Includes request arrival schedule and warm/cold measurement protocol.
    execution_protocol_sha256: String,
    max_input_bytes: u32,
    max_input_tokens: u32,
    /// Maximum number of simultaneous requests, not model context slots.
    concurrency: u32,
    /// Maximum items in one request.
    batch_size: u32,
    context_tokens: u32,
    timeout_ms: Option<u64>,
    generation: Option<Generation>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WorkloadError {
    #[error("invalid expected workload SHA-256")]
    InvalidPin,
    #[error("workload descriptor exceeds byte limit")]
    TooLarge,
    #[error("workload digest does not match the approved pin")]
    DigestMismatch,
    #[error("invalid workload JSON")]
    InvalidJson,
    #[error("unsupported workload schema")]
    UnsupportedSchema,
    #[error("invalid workload descriptor")]
    InvalidDescriptor,
}

/// An immutable descriptor identity validated against a separate approval.
/// No deserialization constructor, no execution authority.
#[derive(Debug)]
pub struct PinnedWorkload {
    digest: String,
    task: InferenceTask,
    mode: RequestMode,
}

impl PinnedWorkload {
    pub fn from_pinned_bytes(bytes: &[u8], expected_sha256: &str) -> Result<Self, WorkloadError> {
        if !valid_digest(expected_sha256) {
            return Err(WorkloadError::InvalidPin);
        }
        if bytes.len() > MAX_WORKLOAD_BYTES {
            return Err(WorkloadError::TooLarge);
        }
        let digest = hex::encode(Sha256::digest(bytes));
        if digest != expected_sha256 {
            return Err(WorkloadError::DigestMismatch);
        }
        let wire: WorkloadWire =
            serde_json::from_slice(bytes).map_err(|_| WorkloadError::InvalidJson)?;
        if wire.schema_version != 1 {
            return Err(WorkloadError::UnsupportedSchema);
        }
        if !wire.is_valid() {
            return Err(WorkloadError::InvalidDescriptor);
        }
        Ok(Self {
            digest,
            task: wire.task,
            mode: wire.mode,
        })
    }

    pub fn sha256(&self) -> &str {
        &self.digest
    }

    pub fn task(&self) -> InferenceTask {
        self.task
    }

    /// Only the transport mode; this does not certify a live prompt matches
    /// the benchmark dataset or its rubric.
    pub(crate) fn is_streaming(&self) -> bool {
        self.mode == RequestMode::Streaming
    }
}

impl WorkloadWire {
    fn is_valid(&self) -> bool {
        let digests = [
            &self.dataset_sha256,
            &self.rubric_sha256,
            &self.harness_sha256,
            &self.preprocessing_sha256,
            &self.execution_protocol_sha256,
        ];
        if !digests.into_iter().all(|value| valid_digest(value))
            || self.max_input_bytes == 0
            || self.max_input_bytes as usize > MAX_TEXT_BYTES
            || self.max_input_tokens == 0
            || self.context_tokens < self.max_input_tokens
            || self.concurrency == 0
            || self.batch_size == 0
            || self.batch_size as usize > MAX_BATCH_SIZE
            || self
                .timeout_ms
                .is_some_and(|ms| ms == 0 || ms > InferenceParams::MAX_TIMEOUT_MS)
        {
            return false;
        }
        match (self.task, self.mode, &self.generation) {
            (
                InferenceTask::TextGeneration,
                RequestMode::Unary | RequestMode::Streaming,
                Some(g),
            ) => self.valid_generation(g),
            (InferenceTask::Embedding, RequestMode::TypedBatch, None) => self.batch_size > 1,
            (
                InferenceTask::Embedding | InferenceTask::Classification,
                RequestMode::TypedSingle,
                None,
            ) => self.batch_size == 1,
            _ => false,
        }
    }

    fn valid_generation(&self, generation: &Generation) -> bool {
        // No silent truncation of benchmark context or generation limits.
        self.batch_size == 1
            && self
                .max_input_tokens
                .checked_add(generation.max_tokens)
                .is_some_and(|total| total <= self.context_tokens)
            && InferenceParams {
                max_tokens: generation.max_tokens as usize,
                temperature: generation.temperature,
                top_p: generation.top_p,
                top_k: generation.top_k as usize,
                stream: self.mode == RequestMode::Streaming,
                timeout_ms: self.timeout_ms,
            }
            .validate()
            .is_ok()
    }
}

#[cfg(test)]
#[path = "selection_workload_tests.rs"]
mod tests;
