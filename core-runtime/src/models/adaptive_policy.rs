//! Operator-only adaptive tier policy (#50 gap 6).
//!
//! Adaptive switching is off unless the operator names a policy file in
//! `GG_CORE_ADAPTIVE_POLICY` and that file sets `"enabled": true`. Nothing on
//! IPC can enable, widen or feed it. Parsing is strict: unknown fields, an
//! unsupported schema, out-of-range values and unpinned inputs are refused.
//! Tiers are listed from the lowest (cheapest) to the highest quality; every
//! tier is a CPU GGUF text-generation model pinned by path and SHA-256.
//! A switch is only ever the existing authenticated cold-switch coordinator
//! (operator authority, drain before unload, verified rollback).
//! Optional `host_memory`, `vram` and per-tier `vram_bytes` add advisory
//! memory gates (`adaptive_policy_memory.rs`); without them nothing changes.

use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use super::artifact_set::ArtifactSetError;
use super::backend_capabilities::InferenceTask;
use super::lifecycle::MAX_RELEASE_WAIT;
use super::selection_evidence::{valid_digest, CatalogError};
use super::selection_workload::WorkloadError;

#[path = "adaptive_policy_load.rs"]
mod load;
pub use load::{load_adaptive_policy, load_adaptive_policy_from_env, LoadedAdaptivePolicy};
#[path = "adaptive_policy_memory.rs"]
mod memory;
pub use memory::{HostMemoryPolicy, VramPolicy};

pub const ADAPTIVE_POLICY_ENV: &str = "GG_CORE_ADAPTIVE_POLICY";
pub const MAX_POLICY_BYTES: usize = 65_536;
const SCHEMA_VERSION: u16 = 1;
const MAX_TIERS: usize = 8;

/// A file the operator pinned by SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedFile {
    pub path: String,
    pub sha256: String,
}

/// One tier: a `models/`-relative GGUF file with its exact digest and an
/// optional pinned artifact-set inventory naming exactly those weights.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveTier {
    pub id: String,
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub artifact_manifest: Option<PinnedFile>,
    /// Measured per-process VRAM at `vram.measured_gpu_layers` (with `vram`).
    #[serde(default)]
    pub vram_bytes: Option<u64>,
}

fn yes() -> bool {
    true
}

/// The validated policy. Durations are milliseconds on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveSelectionPolicy {
    pub schema_version: u16,
    #[serde(default)]
    pub enabled: bool,
    pub task: InferenceTask,
    pub tiers: Vec<AdaptiveTier>,
    /// Minimum time on a tier before another switch is considered.
    pub dwell_ms: u64,
    /// Minimum time after any switch attempt before the next one.
    pub cooldown_ms: u64,
    pub window_ms: u64,
    pub max_switches_per_window: u32,
    /// Required relative p95 gain for a step down, 0..=10000.
    pub min_improvement_bps: u16,
    pub quality_floor_bps: u16,
    #[serde(default = "yes")]
    pub require_custody: bool,
    /// Queue depth at or above which the controller steps one tier down.
    pub pressure_queue_depth: usize,
    /// Queue depth at or below which the controller steps one tier up.
    pub idle_queue_depth: usize,
    /// Optional oldest matching queued-request age for pressure downshift.
    #[serde(default)]
    pub pressure_queue_wait_ms: Option<u64>,
    /// Optional qualified inference p95 ceiling for any candidate tier.
    #[serde(default)]
    pub max_candidate_p95_ms: Option<u64>,
    pub release_wait_ms: u64,
    pub evaluate_every_ms: u64,
    pub evidence_catalog: PinnedFile,
    pub workload: PinnedFile,
    /// Optional host RAM gate (#137); absent means no host reading is taken.
    #[serde(default)]
    pub host_memory: Option<HostMemoryPolicy>,
    /// Optional device memory gate (#137); absent means no device reading.
    #[serde(default)]
    pub vram: Option<VramPolicy>,
}

#[derive(Debug, Error)]
pub enum AdaptivePolicyError {
    #[error("cannot read adaptive input: {0}")]
    Read(String),
    #[error("adaptive input exceeds its byte limit")]
    TooLarge,
    #[error("invalid adaptive policy JSON")]
    InvalidJson,
    #[error("invalid adaptive policy: {0}")]
    Invalid(&'static str),
    #[error("tier {0} path refused by the model loader")]
    TierPath(usize),
    #[error("tier {0} artifact set does not bind to its weights: {1}")]
    TierArtifactSet(usize, ArtifactSetError),
    #[error("evidence catalog refused: {0}")]
    Catalog(CatalogError),
    #[error("workload descriptor refused: {0}")]
    Workload(WorkloadError),
}

impl AdaptiveSelectionPolicy {
    /// Parse and validate policy bytes (no file system access).
    pub fn from_json(bytes: &[u8]) -> Result<Self, AdaptivePolicyError> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(AdaptivePolicyError::TooLarge);
        }
        let policy: Self =
            serde_json::from_slice(bytes).map_err(|_| AdaptivePolicyError::InvalidJson)?;
        policy.validate().map_err(AdaptivePolicyError::Invalid)?;
        Ok(policy)
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("unsupported schema_version");
        }
        if self.task != InferenceTask::TextGeneration {
            return Err("only text_generation tiers are supported");
        }
        if !self.require_custody {
            return Err("require_custody=false is not supported: the cold-switch coordinator requires a verified source");
        }
        self.validate_limits()?;
        self.validate_tiers()?;
        self.validate_memory()?;
        let pins = [&self.evidence_catalog, &self.workload];
        if pins
            .iter()
            .any(|p| p.path.is_empty() || !valid_digest(&p.sha256))
        {
            return Err("evidence_catalog and workload need a path and a lowercase SHA-256 pin");
        }
        Ok(())
    }

    fn validate_limits(&self) -> Result<(), &'static str> {
        let max_wait = u64::try_from(MAX_RELEASE_WAIT.as_millis()).unwrap_or(u64::MAX);
        if self.window_ms == 0 || !(1..=256).contains(&self.max_switches_per_window) {
            return Err("window_ms must be nonzero and switch budget within 1..=256");
        }
        if [self.pressure_queue_wait_ms, self.max_candidate_p95_ms]
            .into_iter()
            .flatten()
            .any(|ms| ms == 0 || ms > crate::engine::InferenceParams::MAX_TIMEOUT_MS)
        {
            return Err(
                "adaptive latency limits must be positive and within the inference timeout bound",
            );
        }
        if self.evaluate_every_ms < 100 {
            return Err("evaluate_every_ms must be at least 100");
        }
        if self.release_wait_ms == 0 || self.release_wait_ms > max_wait {
            return Err("release_wait_ms must be within 1..=120000");
        }
        if self.min_improvement_bps > 10_000 || self.quality_floor_bps > 10_000 {
            return Err("basis points must be within 0..=10000");
        }
        if self.idle_queue_depth >= self.pressure_queue_depth {
            return Err("idle_queue_depth must be below pressure_queue_depth");
        }
        Ok(())
    }

    fn validate_tiers(&self) -> Result<(), &'static str> {
        if self.tiers.len() < 2 || self.tiers.len() > MAX_TIERS {
            return Err("between 2 and 8 tiers are required");
        }
        for (index, tier) in self.tiers.iter().enumerate() {
            if !valid_tier(tier) {
                return Err("tier needs an id, a models/*.gguf path and a lowercase SHA-256");
            }
            let earlier = &self.tiers[..index];
            if earlier
                .iter()
                .any(|t| t.id == tier.id || t.path == tier.path)
            {
                return Err("tier ids and paths must be unique");
            }
        }
        Ok(())
    }

    pub fn dwell(&self) -> Duration {
        Duration::from_millis(self.dwell_ms)
    }

    pub fn cooldown(&self) -> Duration {
        Duration::from_millis(self.cooldown_ms)
    }

    pub fn window(&self) -> Duration {
        Duration::from_millis(self.window_ms)
    }

    pub fn release_wait(&self) -> Duration {
        Duration::from_millis(self.release_wait_ms)
    }

    pub fn evaluate_every(&self) -> Duration {
        Duration::from_millis(self.evaluate_every_ms)
    }
}

fn valid_tier(tier: &AdaptiveTier) -> bool {
    let id_ok = !tier.id.is_empty()
        && tier.id.len() <= 128
        && tier
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    let path_ok = tier.path.starts_with("models/") && tier.path.ends_with(".gguf");
    let manifest_ok = tier
        .artifact_manifest
        .as_ref()
        .is_none_or(|m| !m.path.is_empty() && valid_digest(&m.sha256));
    id_ok && path_ok && valid_digest(&tier.sha256) && manifest_ok
}

#[cfg(test)]
#[path = "adaptive_policy_tests.rs"]
mod tests;
