//! `selection_trace_request` handler (sidecar `impl IpcHandler`; Section 4
//! Razor: `handler.rs` is over cap). Dispatched after `require_auth`.
//!
//! Read-only and advisory (#50): it reads the capability snapshot and the
//! local hardware profile, runs the planner with an authority-free policy,
//! and returns the explanation. It never loads, unloads, switches, reserves
//! memory or enqueues work.

use super::handler::IpcHandler;
use super::protocol::IpcMessage;
use super::protocol_adaptive_types::ADAPTIVE_STATUS_FEATURE;
use super::protocol_selection_types::{
    SelectionTraceRequest, SelectionTraceResponse, SELECTION_TRACE_FEATURE,
};
use super::protocol_typed::TYPED_INFERENCE_FEATURE;
use crate::models::capability_snapshot::capability_snapshot;
use crate::models::environment_identity::cached_environment_sha256;
use crate::models::hardware_profile::HardwareProfile;
use crate::models::runtime_identity::cached_runtime_sha256;
use crate::models::selection_trace::{selection_trace, SelectionTraceInput};

/// Additive protocol features this daemon advertises in `handshake_ack`.
pub(super) fn handshake_features() -> Vec<String> {
    let mut features = vec![
        TYPED_INFERENCE_FEATURE.to_string(),
        SELECTION_TRACE_FEATURE.to_string(),
        ADAPTIVE_STATUS_FEATURE.to_string(),
    ];
    if cfg!(feature = "gguf") {
        features.push(super::protocol_structured::STRUCTURED_INFERENCE_FEATURE.to_string());
        features.push(super::protocol_structured::TOOL_INTENT_FEATURE.to_string());
    }
    features
}

impl IpcHandler {
    /// Validate host policy, then explain the planner's choice over the
    /// daemon's own facts. Invalid policy answers `error{code:400}`.
    pub(super) async fn handle_selection_trace(
        &self,
        request: SelectionTraceRequest,
    ) -> IpcMessage {
        if let Err(reason) = request.validate() {
            return IpcMessage::Error {
                code: 400,
                message: reason.to_string(),
            };
        }
        let snapshot = capability_snapshot(
            &self.model_lifecycle,
            &self.inference_engine,
            self.config.require_auth,
        )
        .await;
        let hardware = HardwareProfile::detect_with_limits(self.model_lifecycle.resource_limits());
        let input = trace_input(request);
        let mut trace = selection_trace(&snapshot, &hardware, &input);
        // Read-only: computed at daemon boot before the syscall filter (the
        // executable path lookup is not on the seccomp allowlist); never
        // computed here, so an unwarmed embedded handler reports `null`.
        trace.runtime_sha256 = cached_runtime_sha256();
        trace.environment_sha256 = cached_environment_sha256();
        // Serializing plain structs of strings, integers and enums cannot fail;
        // `null` would be reported rather than a fabricated trace.
        let value = serde_json::to_value(&trace).unwrap_or(serde_json::Value::Null);
        IpcMessage::SelectionTraceResponse(SelectionTraceResponse::new(value))
    }
}

/// Wire request to models-layer input; `models` never imports `ipc`.
fn trace_input(request: SelectionTraceRequest) -> SelectionTraceInput {
    let mut input = SelectionTraceInput::new(request.task);
    input.preference = request.preference;
    input.require_streaming = request.require_streaming;
    input.allowed_model_ids = request.allowed_model_ids;
    input.quality_floor_bps = request.quality_floor_bps;
    input.max_model_memory_bytes = request.max_model_memory_bytes;
    input.max_estimated_total_ms = request.max_estimated_total_ms;
    input
}
