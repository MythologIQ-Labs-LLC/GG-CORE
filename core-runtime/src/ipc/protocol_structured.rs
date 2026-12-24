//! Additive unary structured generation wire contract (#315).
//! Clients must discover the feature on their authenticated connection.
//! Schema and output are JSON text, not pre-parsed JSON Values: preserve
//! duplicate-key detection and exact integers across language bindings.

use serde::{Deserialize, Serialize};

use super::protocol_types::{InferenceErrorCode, RequestId};
use crate::engine::{
    structured::{
        StructuredContract, MAX_OUTPUT_BYTES, MAX_SCHEMA_BYTES, MAX_STRUCTURED_OUTPUT_TOKENS,
    },
    InferenceInput, InferenceParams,
};

pub const STRUCTURED_INFERENCE_FEATURE: &str = "structured_inference_v1";
/// The restricted discriminated tool-intent schema is supported by this daemon.
pub const TOOL_INTENT_FEATURE: &str = "tool_intent_v1";
pub const MAX_STRUCTURED_TIMEOUT_MS: u64 = 300_000;
/// Wire name for the engine's single structured output-token ceiling.
pub const MAX_STRUCTURED_TOKENS: usize = MAX_STRUCTURED_OUTPUT_TOKENS;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredInferenceRequest {
    pub request_id: RequestId,
    pub model_id: String,
    pub prompt: String,
    pub schema_json: String,
    pub parameters: StructuredParameters,
}

// Deliberately do not include prompt or schema in debug/log output.
impl std::fmt::Debug for StructuredInferenceRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StructuredInferenceRequest")
            .field("request_id", &self.request_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredParameters {
    pub max_tokens: usize,
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: usize,
    pub timeout_ms: u64,
}

impl StructuredInferenceRequest {
    pub fn validate(&self) -> Result<(InferenceParams, StructuredContract), &'static str> {
        if self.model_id.is_empty()
            || self.model_id.len() > 256
            || self.model_id.chars().any(char::is_control)
            || self.prompt.len() > crate::engine::MAX_TEXT_BYTES
            || self.schema_json.len() > MAX_SCHEMA_BYTES
        {
            return Err("structured request exceeds input limits or has invalid model ID");
        }
        if !(1..=MAX_STRUCTURED_TIMEOUT_MS).contains(&self.parameters.timeout_ms)
            || !(1..=MAX_STRUCTURED_TOKENS).contains(&self.parameters.max_tokens)
            || self.parameters.top_k > i32::MAX as usize
        {
            return Err("invalid structured generation limits");
        }
        let params = InferenceParams {
            max_tokens: self.parameters.max_tokens,
            temperature: self.parameters.temperature,
            top_p: self.parameters.top_p,
            top_k: self.parameters.top_k,
            stream: false,
            timeout_ms: Some(self.parameters.timeout_ms),
        };
        params
            .validate()
            .map_err(|_| "invalid structured generation parameters")?;
        InferenceInput::Text(self.prompt.clone())
            .validate()
            .map_err(|_| "invalid structured prompt")?;
        let contract = StructuredContract::compile(self.schema_json.as_bytes())
            .map_err(|_| "invalid or unsupported structured schema")?;
        Ok((params, contract))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredInferenceResponse {
    pub request_id: RequestId,
    pub outcome: StructuredOutcome,
}

impl std::fmt::Debug for StructuredInferenceResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StructuredInferenceResponse")
            .field("request_id", &self.request_id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum StructuredOutcome {
    Complete {
        json: String,
        tokens_generated: usize,
    },
    Refused {
        error: String,
        error_code: InferenceErrorCode,
    },
}

impl StructuredInferenceResponse {
    pub(crate) fn complete(id: RequestId, json: String, tokens_generated: usize) -> Self {
        if json.is_empty()
            || json.len() > MAX_OUTPUT_BYTES
            || !(1..=MAX_STRUCTURED_TOKENS).contains(&tokens_generated)
        {
            return Self::error(
                id,
                "invalid structured worker result",
                InferenceErrorCode::ExecutionFailed,
            );
        }
        Self {
            request_id: id,
            outcome: StructuredOutcome::Complete {
                json,
                tokens_generated,
            },
        }
    }

    pub fn error(id: RequestId, message: &str, code: InferenceErrorCode) -> Self {
        Self {
            request_id: id,
            outcome: StructuredOutcome::Refused {
                error: message.to_string(),
                error_code: code,
            },
        }
    }
}

#[cfg(test)]
#[path = "protocol_structured_tests.rs"]
mod tests;
