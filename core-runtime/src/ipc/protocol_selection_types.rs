//! `selection_trace_request` / `selection_trace_response` payloads
//! (additive in V1; #50). Kept out of `protocol_types.rs` (Section 4 Razor).
//!
//! The request carries host POLICY only (task, degraded-mode preference,
//! limits, allow-list). It denies unknown fields, so a client cannot smuggle
//! offers, scores or other evidence: the daemon builds every candidate from
//! its own capability snapshot. The response `trace` is opaque JSON produced
//! only by serializing the output-only `models::selection_trace::SelectionTrace`;
//! the server never deserializes a trace. A trace is advisory: it is never
//! authority to load, unload, switch or execute.

use serde::{Deserialize, Serialize};

use crate::models::backend_capabilities::InferenceTask;
use crate::models::model_selection_policy::DegradedModelPreference;

/// Protocol feature advertised in `handshake_ack.features`.
pub const SELECTION_TRACE_FEATURE: &str = "selection_trace_v1";
/// Upper bound on a host allow-list.
pub const MAX_TRACE_ALLOWED_IDS: usize = 64;
/// Upper bound on one allow-listed model id, in bytes.
pub const MAX_TRACE_MODEL_ID_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SelectionTraceRequest {
    pub task: InferenceTask,
    #[serde(default)]
    pub preference: DegradedModelPreference,
    #[serde(default)]
    pub require_streaming: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_model_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_floor_bps: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_model_memory_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_estimated_total_ms: Option<u64>,
}

impl SelectionTraceRequest {
    /// A request with every optional policy field at its default.
    pub fn new(task: InferenceTask) -> Self {
        Self {
            task,
            preference: DegradedModelPreference::default(),
            require_streaming: false,
            allowed_model_ids: None,
            quality_floor_bps: None,
            max_model_memory_bytes: None,
            max_estimated_total_ms: None,
        }
    }

    pub fn with_preference(mut self, preference: DegradedModelPreference) -> Self {
        self.preference = preference;
        self
    }

    pub fn with_require_streaming(mut self, require: bool) -> Self {
        self.require_streaming = require;
        self
    }

    pub fn with_allowed(mut self, ids: Vec<String>) -> Self {
        self.allowed_model_ids = Some(ids);
        self
    }

    /// Bounds checked after authentication. Values the planner would treat
    /// as invalid policy are refused here with a clear message instead.
    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(ids) = &self.allowed_model_ids {
            if ids.len() > MAX_TRACE_ALLOWED_IDS {
                return Err("allowed_model_ids exceeds 64 entries");
            }
            if ids
                .iter()
                .any(|id| id.is_empty() || id.len() > MAX_TRACE_MODEL_ID_BYTES)
            {
                return Err("allowed_model_ids entries must be 1..=256 bytes");
            }
        }
        if self.quality_floor_bps.is_some_and(|bps| bps > 10_000) {
            return Err("quality_floor_bps must be at most 10000");
        }
        if self.max_model_memory_bytes == Some(0) || self.max_estimated_total_ms == Some(0) {
            return Err("limits must be nonzero when present");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SelectionTraceResponse {
    pub trace: serde_json::Value,
}

impl SelectionTraceResponse {
    pub fn new(trace: serde_json::Value) -> Self {
        Self { trace }
    }
}

#[cfg(test)]
#[path = "protocol_selection_tests.rs"]
mod tests;
