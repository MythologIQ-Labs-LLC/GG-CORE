// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! `infer` request and output: plain text (default), streamed text
//! (`--stream`) or one JSON object with usage (`--json`, non-streaming).
//!
//! JSON keys: `output`, `tokens_generated`, and, when the daemon reported
//! them, `prompt_tokens`, `completion_tokens`, `finish_reason`
//! (`stop|length|cancelled|deadline|error`). An older daemon's reply simply
//! lacks the usage keys.

use serde::Serialize;

use super::{CliError, CliIpcClient};
use crate::engine::InferenceParams;
use crate::ipc::protocol::{
    decode_message, encode_message, InferenceRequest, InferenceResponse, IpcMessage, RequestId,
    WireFinishReason,
};

/// The `infer --json` object.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InferJson {
    pub output: String,
    pub tokens_generated: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<WireFinishReason>,
}

impl From<InferenceResponse> for InferJson {
    fn from(r: InferenceResponse) -> Self {
        Self {
            output: r.output,
            tokens_generated: r.tokens_generated,
            prompt_tokens: r.prompt_tokens,
            completion_tokens: r.completion_tokens,
            finish_reason: r.finish_reason,
        }
    }
}

/// The full reply for `expected_id`. A reply for another request, an error
/// reply or an unexpected frame is an error; another request's output is
/// never returned.
pub fn decode_full_reply(
    bytes: &[u8],
    expected_id: RequestId,
) -> Result<InferenceResponse, CliError> {
    match decode_message(bytes).map_err(|e| CliError::Protocol(e.to_string()))? {
        IpcMessage::InferenceResponse(r) if r.request_id != expected_id => Err(CliError::Protocol(
            "Inference response request ID mismatch".into(),
        )),
        IpcMessage::InferenceResponse(r) => match r.error {
            Some(err) => Err(CliError::Protocol(err)),
            None => Ok(r),
        },
        IpcMessage::Error { message, .. } => Err(CliError::Protocol(message)),
        _ => Err(CliError::Protocol("Unexpected response type".into())),
    }
}

impl CliIpcClient {
    /// Non-streaming inference returning the whole reply (with usage).
    pub async fn send_inference_full(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
    ) -> Result<InferenceResponse, CliError> {
        let request_id = RequestId(1);
        let message = IpcMessage::InferenceRequest(InferenceRequest {
            request_id,
            model_id: model_id.to_string(),
            prompt: prompt.to_string(),
            parameters: params.clone(),
        });
        let bytes = encode_message(&message).map_err(|e| CliError::Protocol(e.to_string()))?;
        let reply = self.send_receive_authenticated(&bytes).await?;
        decode_full_reply(&reply, request_id)
    }
}

/// Send one `infer` request and print its result. Exit code 0 on success,
/// 1 on any failure (including `--json` combined with `--stream`).
pub async fn run_infer(
    client: &CliIpcClient,
    model_id: &str,
    prompt: &str,
    params: &InferenceParams,
    stream: bool,
    json: bool,
) -> i32 {
    if stream && json {
        eprintln!("--json is not supported with --stream");
        return 1;
    }
    let printed = if json {
        let reply = client.send_inference_full(model_id, prompt, params).await;
        reply.and_then(|r| {
            serde_json::to_string(&InferJson::from(r))
                .map_err(|e| CliError::Protocol(e.to_string()))
        })
    } else if stream {
        // Streamed text is printed as it arrives.
        let streamed = client.send_streaming_inference(model_id, prompt, params);
        streamed.await.map(|_| String::new())
    } else {
        client.send_inference(model_id, prompt, params).await
    };
    match printed {
        Ok(_) if stream => {}
        Ok(text) => println!("{text}"),
        Err(e) => {
            eprintln!("Error: {}", e);
            return 1;
        }
    }
    0
}

#[cfg(test)]
#[path = "infer_output_tests.rs"]
mod tests;
