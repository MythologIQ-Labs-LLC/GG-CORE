//! `embed` and `classify` CLI commands over the governed typed IPC protocol.
//!
//! The CLI never executes a model itself: it authenticates with
//! `CORE_AUTH_TOKEN`, sends one `typed_inference_request`, and prints the
//! typed JSON result. All policy is enforced by the daemon.

use std::io::{self, Read};
use std::time::Duration;

use super::{get_socket_path, CliError, CliIpcClient};
use crate::engine::output::{valid_classification, valid_embedding};
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage, RequestId};
use crate::ipc::protocol_typed::{
    TypedInferenceRequest, TypedInput, TypedResult, TypedTask, TYPED_INFERENCE_FEATURE,
};

/// Client-side grace beyond the daemon-enforced deadline (as for `infer`).
const CLIENT_GRACE_MS: u64 = 5_000;
const DEFAULT_TIMEOUT_MS: u64 = 120_000;

impl CliIpcClient {
    /// Send one authenticated typed request and return its typed result.
    pub async fn send_typed(
        &self,
        request: TypedInferenceRequest,
    ) -> Result<TypedResult, CliError> {
        let request_id = request.request_id;
        let shape = ReplyShape::from_request(&request)?;
        let bytes = encode_message(&IpcMessage::TypedInferenceRequest(request))
            .map_err(|e| CliError::Protocol(e.to_string()))?;
        // An authenticated legacy daemon may not understand typed frames.
        // Demand the additive protocol feature on the SAME connection before
        // sending any typed request; a missing list is an explicit refusal.
        let mut stream = self.connect_authenticated().await?;
        let features = self.handshake_features_on(&mut stream).await?;
        ensure_typed_feature(&features)?;
        let reply = self.exchange_data(&mut stream, &bytes).await?;
        let result = decode_typed_reply(&reply, request_id)?;
        shape.validate(&result)?;
        Ok(result)
    }
}

/// Capture the expected result shape before moving the request onto the wire.
#[derive(Debug, Clone, Copy)]
enum ReplyShape {
    Embedding,
    Batch(usize),
    Classification,
}

impl ReplyShape {
    fn from_request(request: &TypedInferenceRequest) -> Result<Self, CliError> {
        match (&request.task, &request.input) {
            (TypedTask::Embedding, TypedInput::Single(_)) => Ok(Self::Embedding),
            (TypedTask::Embedding, TypedInput::Batch(items))
                if (1..=crate::engine::MAX_BATCH_SIZE).contains(&items.len()) =>
            {
                Ok(Self::Batch(items.len()))
            }
            (TypedTask::TextClassification, TypedInput::Single(_)) => Ok(Self::Classification),
            _ => Err(CliError::Protocol(
                "unsupported typed task/input shape".into(),
            )),
        }
    }

    fn validate(self, result: &TypedResult) -> Result<(), CliError> {
        let valid = match (self, result) {
            (Self::Embedding, TypedResult::Embedding(item)) => {
                valid_embedding(&item.vector, item.dimensions)
            }
            (Self::Batch(count), TypedResult::EmbeddingBatch { items }) => {
                items.len() == count
                    && items.first().is_some_and(|first| {
                        items.iter().all(|item| {
                            item.dimensions == first.dimensions
                                && valid_embedding(&item.vector, item.dimensions)
                        })
                    })
            }
            (
                Self::Classification,
                TypedResult::Classification {
                    label,
                    confidence,
                    all_labels,
                },
            ) => valid_classification(
                label,
                *confidence,
                all_labels
                    .iter()
                    .map(|item| (item.label.as_str(), item.confidence)),
            ),
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(CliError::Protocol(
                "typed result violates requested task or shape".into(),
            ))
        }
    }
}

fn ensure_typed_feature(features: &[String]) -> Result<(), CliError> {
    if features
        .iter()
        .any(|feature| feature == TYPED_INFERENCE_FEATURE)
    {
        Ok(())
    } else {
        Err(CliError::Protocol(
            "daemon does not advertise typed_inference_v1; typed inference unsupported".into(),
        ))
    }
}

fn decode_typed_reply(bytes: &[u8], expected_id: RequestId) -> Result<TypedResult, CliError> {
    match decode_message(bytes).map_err(|e| CliError::Protocol(e.to_string()))? {
        IpcMessage::TypedInferenceResponse(resp) if resp.request_id != expected_id => Err(
            CliError::Protocol("Typed inference response request ID mismatch".into()),
        ),
        IpcMessage::TypedInferenceResponse(resp) => {
            match (resp.result, resp.error, resp.error_code) {
                (Some(result), None, None) => Ok(result),
                (None, Some(err), _) => Err(CliError::Protocol(err)),
                _ => Err(CliError::Protocol("invalid typed response outcome".into())),
            }
        }
        IpcMessage::Error { message, .. } => Err(CliError::Protocol(message)),
        _ => Err(CliError::Protocol("Unexpected response type".into())),
    }
}

/// Parsed `embed`/`classify` arguments.
#[derive(Debug, PartialEq)]
pub struct TypedArgs {
    pub model_id: String,
    pub texts: Vec<String>,
    pub stdin: bool,
    pub timeout_ms: u64,
}

/// Parse `--model ID` with repeated `--text` or one `--stdin`.
pub fn parse_typed_args(args: &[String]) -> Result<TypedArgs, String> {
    let (mut model_id, mut texts, mut timeout_ms) = (None, Vec::new(), DEFAULT_TIMEOUT_MS);
    let mut stdin = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--stdin" {
            if stdin {
                return Err("--stdin must not be repeated".into());
            }
            stdin = true;
            i += 1;
            continue;
        }
        let value = args.get(i + 1).cloned();
        match (args[i].as_str(), value) {
            ("--model", Some(v)) if model_id.is_none() => model_id = Some(v),
            ("--text", Some(v)) => texts.push(v),
            ("--timeout-ms", Some(v)) => {
                timeout_ms = v
                    .parse()
                    .ok()
                    .filter(|ms| *ms > 0)
                    .ok_or("--timeout-ms must be > 0")?
            }
            (flag, _) => return Err(format!("unexpected or incomplete argument: {flag}")),
        }
        i += 2;
    }
    let model_id = model_id.ok_or("--model is required")?;
    if stdin && !texts.is_empty() {
        return Err("--stdin cannot be combined with --text".into());
    }
    if !stdin && texts.is_empty() {
        return Err("at least one --text or --stdin is required".into());
    }
    Ok(TypedArgs {
        model_id,
        texts,
        stdin,
        timeout_ms,
    })
}

/// Read exactly one UTF-8 document, bounded before allocating or submitting.
/// Preserve whitespace, refuse oversize/invalid input and never echo its bytes.
fn read_stdin_text(reader: impl Read) -> Result<String, String> {
    use crate::engine::MAX_TEXT_BYTES;
    let mut bytes = Vec::new();
    reader
        .take((MAX_TEXT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "failed to read stdin".to_string())?;
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(format!("stdin exceeds {MAX_TEXT_BYTES} bytes"));
    }
    if bytes.is_empty() {
        return Err("stdin cannot be empty".into());
    }
    String::from_utf8(bytes).map_err(|_| "stdin is not valid UTF-8".into())
}

/// Run `embed` or `classify`. Returns a process exit code.
pub async fn run_typed(task: TypedTask, args: &[String]) -> i32 {
    let mut parsed = match parse_typed_args(args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}\nUsage: gg-core-cli embed|classify --model ID (--text T [--text T2 ...] | --stdin) [--timeout-ms MS]");
            return 1;
        }
    };
    if parsed.stdin {
        match read_stdin_text(io::stdin().lock()) {
            Ok(text) => parsed.texts.push(text),
            Err(error) => {
                eprintln!("Error: {error}");
                return 1;
            }
        }
    }
    let input = match parsed.texts.len() {
        1 => TypedInput::Single(parsed.texts.into_iter().next().unwrap_or_default()),
        _ => TypedInput::Batch(parsed.texts),
    };
    let request = TypedInferenceRequest {
        request_id: RequestId(1),
        model_id: parsed.model_id,
        task,
        input,
        timeout_ms: Some(parsed.timeout_ms),
    };
    let client = CliIpcClient::new(get_socket_path()).with_timeout(Duration::from_millis(
        parsed.timeout_ms.saturating_add(CLIENT_GRACE_MS),
    ));
    match client.send_typed(request).await {
        Ok(result) => match serde_json::to_string(&result) {
            Ok(json) => {
                println!("{json}");
                0
            }
            Err(e) => {
                eprintln!("Error: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

#[cfg(test)]
#[path = "typed_cmd_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "typed_stdin_tests.rs"]
mod stdin_tests;
