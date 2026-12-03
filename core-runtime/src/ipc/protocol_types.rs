//! Wire format types and schema for IPC messages.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::engine::InferenceParams;
use crate::health::HealthReport;
use crate::telemetry::{ExportableSpan, MetricsSnapshot};

// `ModelInfo`/`ModelsListResponse` live in `protocol_model_types` (WS2
// Razor move); `protocol` re-exports both modules, so paths are unchanged.
use super::protocol_model_types::ModelsListResponse;
use super::protocol_usage_types::WireFinishReason;

pub const CURRENT_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::V1;
pub const MIN_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::V1;

/// Protocol version for negotiating encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProtocolVersion {
    #[default]
    V1,
    V2,
}

impl ProtocolVersion {
    pub fn is_supported(&self) -> bool {
        matches!(self, ProtocolVersion::V1 | ProtocolVersion::V2)
    }

    pub fn negotiate(client_requested: Option<ProtocolVersion>) -> ProtocolVersion {
        let requested = client_requested.unwrap_or_default();
        if requested.is_supported() {
            requested
        } else {
            CURRENT_PROTOCOL_VERSION
        }
    }
}

#[derive(Error, Debug)]
pub enum ProtocolError {
    #[error("Invalid message format: {0}")]
    InvalidFormat(String),
    #[error("Missing required field: {0}")]
    MissingField(String),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Message too large: {size} bytes (max {max})")]
    MessageTooLarge { size: usize, max: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);

/// Inference request from caller.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferenceRequest {
    pub request_id: RequestId,
    pub model_id: String,
    pub prompt: String,
    pub parameters: InferenceParams,
}

impl InferenceRequest {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.model_id.is_empty() {
            return Err(ProtocolError::MissingField("model_id".into()));
        }
        if self.prompt.is_empty() {
            return Err(ProtocolError::MissingField("prompt".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceErrorCode {
    AdmissionRejected,
    ExecutionFailed,
    ModelNotLoaded,
    InputInvalid,
    ShuttingDown,
    /// The caller cancelled the request (`cancel_request` or disconnect).
    Cancelled,
    /// The request's `timeout_ms` elapsed before it completed.
    DeadlineExceeded,
    /// The selected model does not implement the requested typed task.
    UnsupportedTask,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferenceResponse {
    pub request_id: RequestId,
    pub output: String,
    pub tokens_generated: usize,
    pub finished: bool,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<InferenceErrorCode>,
    /// Usage (additive, `protocol_usage_types`); omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<WireFinishReason>,
}

impl InferenceResponse {
    pub fn success(
        request_id: RequestId,
        output: String,
        tokens_generated: usize,
        finished: bool,
    ) -> Self {
        Self {
            request_id,
            output,
            tokens_generated,
            finished,
            error: None,
            error_code: None,
            prompt_tokens: None,
            completion_tokens: None,
            finish_reason: None,
        }
    }

    pub fn error(request_id: RequestId, error: String) -> Self {
        Self::error_coded(request_id, error, InferenceErrorCode::ExecutionFailed)
    }

    pub fn error_coded(request_id: RequestId, error: String, code: InferenceErrorCode) -> Self {
        let mut response = Self::success(request_id, String::new(), 0, true);
        response.error = Some(error);
        response.error_code = Some(code);
        response.finish_reason = Some(WireFinishReason::from_error_code(code));
        response
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamChunk {
    pub request_id: RequestId,
    pub token: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub is_final: bool,
    pub error: Option<String>,
    /// Usage on the terminal frame (additive); omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<WireFinishReason>,
}

impl StreamChunk {
    fn frame(id: RequestId, token: u32, text: Option<String>, is_final: bool) -> Self {
        Self {
            request_id: id,
            token,
            text,
            is_final,
            error: None,
            prompt_tokens: None,
            completion_tokens: None,
            finish_reason: None,
        }
    }

    pub fn token(request_id: RequestId, token: u32) -> Self {
        Self::frame(request_id, token, None, false)
    }

    pub fn token_with_text(request_id: RequestId, token: u32, text: String) -> Self {
        Self::frame(request_id, token, Some(text), false)
    }

    pub fn final_token(request_id: RequestId, token: u32) -> Self {
        Self::frame(request_id, token, None, true)
    }

    /// Terminal frame for a normally-completed stream that carries no new token
    /// (the last generated token was already sent as its own `token` frame).
    /// `is_final` with `error == None` marks a clean completion, distinct from
    /// the `error` terminal (B-24a).
    pub fn complete(request_id: RequestId) -> Self {
        Self::frame(request_id, 0, None, true)
    }

    pub fn final_token_with_text(request_id: RequestId, token: u32, text: String) -> Self {
        Self::frame(request_id, token, Some(text), true)
    }

    pub fn error(request_id: RequestId, error: String) -> Self {
        let mut chunk = Self::frame(request_id, 0, None, true);
        chunk.error = Some(error);
        chunk.finish_reason = Some(WireFinishReason::Error);
        chunk
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarmupRequest {
    pub model_id: String,
    #[serde(default = "default_warmup_tokens")]
    pub tokens: usize,
}

fn default_warmup_tokens() -> usize {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarmupResponse {
    pub model_id: String,
    pub success: bool,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

impl WarmupResponse {
    pub fn success(model_id: String, elapsed_ms: u64) -> Self {
        Self {
            model_id,
            success: true,
            error: None,
            elapsed_ms,
        }
    }

    pub fn error(model_id: String, error: String, elapsed_ms: u64) -> Self {
        Self {
            model_id,
            success: false,
            error: Some(error),
            elapsed_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthCheckType {
    Liveness,
    Readiness,
    Full,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckResponse {
    pub check_type: HealthCheckType,
    pub ok: bool,
    pub report: Option<HealthReport>,
}

/// Every IPC frame type. `#[non_exhaustive]` for external crates (#112);
/// see [`crate::ipc::protocol_compat`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum IpcMessage {
    #[serde(rename = "handshake")]
    Handshake {
        token: String,
        #[serde(default)]
        protocol_version: Option<ProtocolVersion>,
    },
    #[serde(rename = "handshake_ack")]
    HandshakeAck {
        session_id: String,
        #[serde(default)]
        protocol_version: ProtocolVersion,
        /// Optional protocol features of this daemon, e.g.
        /// `typed_inference_v1`. Absent for older daemons.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    #[serde(rename = "inference_request")]
    InferenceRequest(InferenceRequest),
    #[serde(rename = "inference_response")]
    InferenceResponse(InferenceResponse),
    #[serde(rename = "stream_chunk")]
    StreamChunk(StreamChunk),
    #[serde(rename = "health_check")]
    HealthCheck { check_type: HealthCheckType },
    #[serde(rename = "health_response")]
    HealthResponse(HealthCheckResponse),
    #[serde(rename = "metrics_request")]
    MetricsRequest,
    #[serde(rename = "metrics_response")]
    MetricsResponse(MetricsSnapshot),
    #[serde(rename = "prometheus_request")]
    PrometheusMetricsRequest,
    #[serde(rename = "prometheus_response")]
    PrometheusMetricsResponse { text: String },
    #[serde(rename = "spans_request")]
    SpansRequest { max_count: usize },
    #[serde(rename = "spans_response")]
    SpansResponse { spans: Vec<ExportableSpan> },
    #[serde(rename = "cancel_request")]
    CancelRequest { request_id: RequestId },
    #[serde(rename = "cancel_response")]
    CancelResponse {
        request_id: RequestId,
        cancelled: bool,
    },
    #[serde(rename = "warmup_request")]
    WarmupRequest(WarmupRequest),
    #[serde(rename = "warmup_response")]
    WarmupResponse(WarmupResponse),
    #[serde(rename = "models_request")]
    ModelsRequest,
    #[serde(rename = "models_response")]
    ModelsResponse(ModelsListResponse),
    #[serde(rename = "model_load_request")]
    ModelLoadRequest(super::protocol_model_types::ModelLoadRequest),
    #[serde(rename = "model_load_response")]
    ModelLoadResponse(super::protocol_model_types::ModelLoadResponse),
    #[serde(rename = "model_unload_request")]
    ModelUnloadRequest(super::protocol_model_types::ModelUnloadRequest),
    #[serde(rename = "model_unload_response")]
    ModelUnloadResponse(super::protocol_model_types::ModelUnloadResponse),
    #[serde(rename = "typed_inference_request")]
    TypedInferenceRequest(super::protocol_typed::TypedInferenceRequest),
    #[serde(rename = "typed_inference_response")]
    TypedInferenceResponse(super::protocol_typed::TypedInferenceResponse),
    #[serde(rename = "structured_inference_request")]
    StructuredInferenceRequest(super::protocol_structured::StructuredInferenceRequest),
    #[serde(rename = "structured_inference_response")]
    StructuredInferenceResponse(super::protocol_structured::StructuredInferenceResponse),
    #[serde(rename = "model_release_wait_request")]
    ModelReleaseWaitRequest(super::protocol_release_types::ModelReleaseWaitRequest),
    #[serde(rename = "model_release_wait_response")]
    ModelReleaseWaitResponse(super::protocol_release_types::ModelReleaseWaitResponse),
    #[serde(rename = "capabilities_request")]
    CapabilitiesRequest,
    #[serde(rename = "capabilities_response")]
    CapabilitiesResponse(super::protocol_capability_types::CapabilitiesResponse),
    #[serde(rename = "model_switch_request")]
    ModelSwitchRequest(super::protocol_switch_types::ModelSwitchRequest),
    #[serde(rename = "model_switch_response")]
    ModelSwitchResponse(super::protocol_switch_types::ModelSwitchStatusResponse),
    #[serde(rename = "model_switch_status_request")]
    ModelSwitchStatusRequest(super::protocol_switch_types::ModelSwitchStatusRequest),
    #[serde(rename = "model_switch_status_response")]
    ModelSwitchStatusResponse(super::protocol_switch_types::ModelSwitchStatusResponse),
    #[serde(rename = "selection_trace_request")]
    SelectionTraceRequest(super::protocol_selection_types::SelectionTraceRequest),
    #[serde(rename = "selection_trace_response")]
    SelectionTraceResponse(super::protocol_selection_types::SelectionTraceResponse),
    #[serde(rename = "adaptive_status_request")]
    AdaptiveStatusRequest,
    #[serde(rename = "adaptive_status_response")]
    AdaptiveStatusResponse(super::protocol_adaptive_types::AdaptiveStatusResponse),
    #[serde(rename = "error")]
    Error { code: u32, message: String },
}
