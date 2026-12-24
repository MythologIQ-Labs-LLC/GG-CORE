//! Authenticated, idempotent cold-switch IPC contract (#137 / #153).
//!
//! An operator supplies a fresh unpredictable 64-hex operation ID and keeps
//! it across reconnects. Repeating exactly the same request cannot evict a
//! second model. Requesting status requires both normal IPC authentication
//! and possession of that operation ID. Entries are bounded and ephemeral.
//!
//! The first implementation must never claim B is *ready* solely because
//! the lifecycle registered a new model handle. "loaded_unverified" is
//! deliberate until a real, task-specific inference probe is qualified.

use serde::{Deserialize, Serialize};

pub const MAX_SWITCH_WAIT_MS: u64 = 120_000;
pub const SWITCH_OPERATION_ID_HEX_LEN: usize = 64;

fn valid_operation_id(id: &str) -> bool {
    id.len() == SWITCH_OPERATION_ID_HEX_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A one-time, operator-issued cold transition. No implicit cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelSwitchRequest {
    pub operation_id: String,
    pub from_id: String,
    pub expected_handle: u64,
    pub to_path: String,
    pub to_id: String,
    pub release_wait_ms: u64,
    /// Optional target artifact-set pin (`protocol_artifact_pin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_manifest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_set_sha256: Option<String>,
}

impl ModelSwitchRequest {
    pub fn new(
        operation_id: String,
        from_id: String,
        expected_handle: u64,
        to_path: String,
        to_id: String,
        release_wait_ms: u64,
    ) -> Self {
        Self {
            operation_id,
            from_id,
            expected_handle,
            to_path,
            to_id,
            release_wait_ms,
            artifact_manifest: None,
            artifact_set_sha256: None,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_operation_id(&self.operation_id) {
            return Err("operation_id must be a fresh 64-character hex token");
        }
        if self.from_id.is_empty()
            || self.from_id.len() > 256
            || self.to_id.is_empty()
            || self.to_id.len() > 256
            || self.to_path.is_empty()
            || self.to_path.len() > 4096
        {
            return Err("invalid source ID, target ID, or relative target path");
        }
        if self.expected_handle == 0 {
            return Err("expected_handle must name a real observed model instance");
        }
        if self.release_wait_ms == 0 || self.release_wait_ms > MAX_SWITCH_WAIT_MS {
            return Err("release_wait_ms must be 1..=120000");
        }
        self.artifact_pin().map(|_| ())
    }
}

/// Query an admitted operation after the original IPC connection disappears.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelSwitchStatusRequest {
    pub operation_id: String,
}

impl ModelSwitchStatusRequest {
    pub fn new(operation_id: String) -> Self {
        Self { operation_id }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_operation_id(&self.operation_id) {
            return Err("operation_id must be 64 lowercase hex characters");
        }
        Ok(())
    }
}

/// Exact state, not an implicit claim that another model is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelSwitchPhase {
    Running,
    Refused,
    ReleasePending,
    LoadedUnverified,
    RolledBackUnverified,
    RollbackFailed,
    Unknown,
}

/// Immediate acceptance or a read-only, authenticated operation lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelSwitchStatusResponse {
    pub operation_id: String,
    pub phase: ModelSwitchPhase,
    /// Always false until a real task-appropriate smoke inference proves
    /// readiness for the exact handle under the current policy.
    pub ready: bool,
    pub from_id: String,
    pub to_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_handle: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// WS2, additive: backend B was loaded into (`gguf`, `onnx`). Present
    /// only with `loaded_unverified`; absent from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_backend: Option<String>,
    /// WS2, additive: the tasks B serves (`text_generation`, `embedding`,
    /// ...). A switch may change the served task; this makes it explicit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_capabilities: Option<Vec<String>>,
}

impl ModelSwitchStatusResponse {
    pub fn new(operation_id: String, from_id: String, to_id: String) -> Self {
        Self {
            operation_id,
            phase: ModelSwitchPhase::Running,
            ready: false,
            from_id,
            to_id,
            to_handle: None,
            detail: None,
            to_backend: None,
            to_capabilities: None,
        }
    }
}

#[cfg(test)]
#[path = "protocol_switch_tests.rs"]
mod tests;
