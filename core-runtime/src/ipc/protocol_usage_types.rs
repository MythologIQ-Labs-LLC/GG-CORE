//! Additive usage-accounting fields for generation replies.
//!
//! `inference_response` and the terminal `stream_chunk` may carry
//! `prompt_tokens`, `completion_tokens` and `finish_reason`. Every field is
//! optional and omitted when unknown, so a reply from an older daemon parses
//! into the new types and a reply from this daemon parses into older types
//! (unknown fields are ignored). A value is only ever a backend-reported
//! fact, never an estimate.

use serde::{Deserialize, Serialize};

use super::protocol_types::{InferenceErrorCode, InferenceResponse, RequestId, StreamChunk};
use crate::engine::{FinishReason, InferenceResult};

/// Why generation stopped, as reported on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireFinishReason {
    /// The model ended generation (end-of-generation token).
    Stop,
    /// `max_tokens` or the context window was reached.
    Length,
    /// The caller cancelled the request.
    Cancelled,
    /// The request's `timeout_ms` elapsed.
    Deadline,
    /// The request failed.
    Error,
}

impl WireFinishReason {
    /// The wire value for a backend finish reason. A content-filter stop is
    /// a successful early end, reported as `stop`.
    pub fn from_engine(reason: &FinishReason) -> Self {
        match reason {
            FinishReason::Stop | FinishReason::ContentFiltered => Self::Stop,
            FinishReason::MaxTokens => Self::Length,
            FinishReason::Timeout => Self::Deadline,
            FinishReason::Cancelled => Self::Cancelled,
        }
    }

    /// The wire value for a failed request with `code`.
    pub fn from_error_code(code: InferenceErrorCode) -> Self {
        match code {
            InferenceErrorCode::Cancelled => Self::Cancelled,
            InferenceErrorCode::DeadlineExceeded => Self::Deadline,
            _ => Self::Error,
        }
    }
}

impl InferenceResponse {
    /// A successful reply carrying the backend's usage facts.
    pub fn from_result(request_id: RequestId, result: InferenceResult) -> Self {
        let mut response = Self::success(
            request_id,
            result.output,
            result.tokens_generated,
            result.finished,
        );
        response.prompt_tokens = result.prompt_tokens;
        response.completion_tokens = Some(result.tokens_generated);
        response.finish_reason = result
            .finish_reason
            .as_ref()
            .map(WireFinishReason::from_engine);
        response
    }
}

impl StreamChunk {
    /// This terminal frame with `finish_reason`. A clean `complete` frame
    /// carries no usage yet: the engine's stream terminal does not report
    /// the stop reason or token counts.
    pub fn with_finish_reason(mut self, finish_reason: WireFinishReason) -> Self {
        self.finish_reason = Some(finish_reason);
        self
    }
}

#[cfg(test)]
#[path = "protocol_usage_tests.rs"]
mod tests;
