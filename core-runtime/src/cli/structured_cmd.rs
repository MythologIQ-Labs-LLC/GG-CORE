//! Structured generation over authenticated IPC, never local inference.
//! No prompt/schema on argv, no partial stdout, no automatic fallback.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use super::{get_socket_path, CliError, CliIpcClient};
use crate::engine::structured::{
    StructuredContract, ToolIntent, ToolIntentContract, MAX_OUTPUT_BYTES, MAX_SCHEMA_BYTES,
};
use crate::engine::MAX_TEXT_BYTES;
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage, RequestId};
use crate::ipc::protocol_structured::{
    StructuredInferenceRequest, StructuredOutcome, STRUCTURED_INFERENCE_FEATURE,
    TOOL_INTENT_FEATURE,
};

#[path = "structured_args.rs"]
mod args;

impl CliIpcClient {
    /// Send one unary request on a feature-advertising authenticated session.
    /// Return original validated JSON text and the generated-token count.
    pub async fn send_structured(
        &self,
        request: StructuredInferenceRequest,
    ) -> Result<(String, usize), CliError> {
        self.send_structured_with_feature(request, None).await
    }

    /// Obtain a schema-validated proposal, not permission to invoke a tool.
    /// The exact host contract compiles the request and independently checks
    /// the reply. Returns the typed intent (data only), its original JSON
    /// text and the generated-token count.
    pub async fn send_tool_intent(
        &self,
        mut request: StructuredInferenceRequest,
        toolset: &ToolIntentContract,
    ) -> Result<(ToolIntent, String, usize), CliError> {
        request.schema_json = toolset.schema_json().to_owned();
        let (json, tokens) = self
            .send_structured_with_feature(request, Some(TOOL_INTENT_FEATURE))
            .await?;
        let intent = toolset
            .validate_output(json.as_bytes())
            .map_err(|_| protocol_error("invalid tool intent"))?;
        Ok((intent, json, tokens))
    }

    async fn send_structured_with_feature(
        &self,
        request: StructuredInferenceRequest,
        required: Option<&str>,
    ) -> Result<(String, usize), CliError> {
        let (_, contract) = request.validate().map_err(protocol_error)?;
        let id = request.request_id;
        let max_tokens = request.parameters.max_tokens;
        let bytes = encode_message(&IpcMessage::StructuredInferenceRequest(request))
            .map_err(|_| protocol_error("could not encode structured request"))?;
        let exchange = async {
            let mut stream = self.connect_authenticated().await?;
            let features = self.handshake_features_on(&mut stream).await;
            require_features(&features.map_err(redact_handshake)?, required)?;
            let reply = self.exchange_data(&mut stream, &bytes).await?;
            decode_reply(&reply, id, max_tokens, &contract)
        };
        // One total budget for connect, handshake, writes and reply, not a
        // fresh timeout for each operation. Drop closes the connection.
        tokio::time::timeout(self.timeout_duration, exchange)
            .await
            .map_err(|_| CliError::Timeout)?
    }
}

/// Exact-name negotiation, checked before the request is written. A daemon
/// that does not advertise the feature never receives the prompt or schema.
fn require_features(features: &[String], required: Option<&str>) -> Result<(), CliError> {
    let has = |name: &str| features.iter().any(|advertised| advertised == name);
    if !has(STRUCTURED_INFERENCE_FEATURE) {
        return Err(protocol_error("daemon lacks structured_inference_v1"));
    }
    if required.is_some_and(|feature| !has(feature)) {
        return Err(protocol_error("daemon lacks tool_intent_v1"));
    }
    Ok(())
}

fn protocol_error(message: &str) -> CliError {
    CliError::Protocol(message.to_owned())
}

/// A handshake refusal can carry daemon-provided text; never print it.
fn redact_handshake(error: CliError) -> CliError {
    match error {
        CliError::Protocol(_) => protocol_error("daemon refused authentication or the handshake"),
        other => other,
    }
}

fn decode_reply(
    bytes: &[u8],
    id: RequestId,
    max_tokens: usize,
    contract: &StructuredContract,
) -> Result<(String, usize), CliError> {
    match decode_message(bytes).map_err(|_| protocol_error("invalid structured response frame"))? {
        IpcMessage::StructuredInferenceResponse(response) if response.request_id == id => {
            match response.outcome {
                StructuredOutcome::Complete {
                    json,
                    tokens_generated,
                } => {
                    if tokens_generated == 0
                        || tokens_generated > max_tokens
                        || json.len() > MAX_OUTPUT_BYTES
                    {
                        return Err(protocol_error("invalid structured response limits"));
                    }
                    contract.validate_output(json.as_bytes()).map_err(|_| {
                        protocol_error("structured response violates requested schema")
                    })?;
                    Ok((json, tokens_generated))
                }
                StructuredOutcome::Refused {
                    error_code: crate::ipc::protocol::InferenceErrorCode::ExecutionFailed,
                    error,
                } if error == crate::engine::structured::TOKEN_LIMIT => {
                    Err(protocol_error("structured request refused (TokenLimit)"))
                }
                StructuredOutcome::Refused { error_code, .. } => Err(CliError::Protocol(format!(
                    "structured request refused ({error_code:?})"
                ))),
            }
        }
        IpcMessage::StructuredInferenceResponse(_) => {
            Err(protocol_error("structured response ID mismatch"))
        }
        IpcMessage::Error { code, .. } => Err(CliError::Protocol(format!(
            "daemon refused request ({code})"
        ))),
        _ => Err(protocol_error("unexpected structured response frame")),
    }
}

fn read_bounded(reader: impl Read, limit: usize) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read structured input")?;
    if bytes.len() > limit || bytes.is_empty() {
        return Err("structured input is empty or exceeds byte limit");
    }
    String::from_utf8(bytes).map_err(|_| "structured input is not valid UTF-8")
}

fn read_file(path: &Path, limit: usize) -> Result<String, &'static str> {
    let file = crate::models::integrity::open_nofollow(path)
        .map_err(|_| "cannot open regular structured input file")?;
    read_bounded(file, limit)
}

async fn execute(parsed: args::Args) -> Result<(), CliError> {
    let (schema_json, toolset) = match parsed.schema {
        args::Schema::Document(path) => (
            read_file(&path, MAX_SCHEMA_BYTES).map_err(protocol_error)?,
            None,
        ),
        args::Schema::Toolset(path) => {
            let raw = read_file(&path, MAX_SCHEMA_BYTES).map_err(protocol_error)?;
            let toolset = ToolIntentContract::compile(raw.as_bytes())
                .map_err(|_| protocol_error("invalid or unsupported toolset"))?;
            (String::new(), Some(toolset))
        }
    };
    let prompt = match parsed.prompt {
        args::Prompt::File(path) => read_file(&path, MAX_TEXT_BYTES),
        args::Prompt::Stdin => read_bounded(std::io::stdin().lock(), MAX_TEXT_BYTES),
    }
    .map_err(protocol_error)?;
    let client = CliIpcClient::new(get_socket_path())
        .with_timeout(Duration::from_millis(parsed.parameters.timeout_ms + 5000));
    let request = StructuredInferenceRequest {
        request_id: RequestId(1),
        model_id: parsed.model,
        prompt,
        schema_json,
        parameters: parsed.parameters,
    };
    let json = match toolset {
        Some(toolset) => client.send_tool_intent(request, &toolset).await?.1,
        None => client.send_structured(request).await?.0,
    };
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{json}")?;
    stdout.flush()?;
    Ok(())
}

pub fn print_help() {
    eprintln!("GG-CORE structured --model ID (--schema FILE | --toolset FILE) (--prompt-file FILE | --stdin)\n\
        [--max-tokens N] [--timeout-ms MS] [--temperature F] [--top-p F] [--top-k N]\n\
        Authenticated unary structured generation. Schema/toolset <=16 KiB, prompt <=64 KiB.\n\
        Toolset mode returns a data-only proposal or no-tool result, never executes tools.\n\
        Defaults: 256 tokens, 120000 ms, temperature 0.7, top_p 0.9, top_k 40.\n\
        stdout contains only completed schema-valid JSON. Refusals go to stderr.\n\
        stdin must reach EOF before inference starts. Use CORE_AUTH_TOKEN and GG_CORE_SOCKET_PATH.");
}

pub async fn run(input: &[String]) -> i32 {
    if input.len() == 1 && matches!(input[0].as_str(), "--help" | "-h") {
        print_help();
        return 0;
    }
    let parsed = match args::parse(input) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("structured: {message}");
            print_help();
            return 2;
        }
    };
    match execute(parsed).await {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("structured: {error}");
            1
        }
    }
}

#[cfg(test)]
#[path = "structured_cmd_tests.rs"]
mod tests;
