//! `models select`: ask the daemon to explain its advisory model selection
//! for a task (#50). The CLI sends host policy only; the daemon builds every
//! candidate from its own facts. Nothing is loaded, unloaded or switched.
//!
//! Exit codes: 0 a trace was received (including one whose action is a
//! refusal); 1 error frame, protocol/auth failure, or a daemon without
//! `selection_trace_v1`; 2 usage error; 3 connection failure.

use serde_json::Value;

use super::{CliError, CliIpcClient};
use crate::ipc::protocol::{
    decode_message, encode_message, IpcMessage, SelectionTraceRequest, SELECTION_TRACE_FEATURE,
};
use crate::models::backend_capabilities::InferenceTask;
use crate::models::model_selection_policy::DegradedModelPreference;

const USAGE: &str =
    "Usage: gg-core-cli models select --task text_generation|embedding|classification \
[--prefer-degraded fastest_eligible|prefer_ready_resident|require_ready_resident] \
[--require-streaming] [--allow ID]... \
[--quality-floor-bps N] [--max-model-memory-bytes N] [--max-estimated-total-ms N] [--json]";

/// Parsed `models select` arguments.
#[derive(Debug, PartialEq)]
pub struct SelectArgs {
    pub request: SelectionTraceRequest,
    pub json: bool,
}

impl CliIpcClient {
    /// Handshake, demand `selection_trace_v1` on the SAME connection, then
    /// send one trace request. A legacy daemon is never sent the frame.
    pub async fn send_selection_trace(
        &self,
        request: SelectionTraceRequest,
    ) -> Result<Value, CliError> {
        let bytes = encode_message(&IpcMessage::SelectionTraceRequest(request))
            .map_err(|e| CliError::Protocol(e.to_string()))?;
        let mut stream = self.connect_authenticated().await?;
        let features = self.handshake_features_on(&mut stream).await?;
        ensure_trace_feature(&features)?;
        let reply = self.exchange_data(&mut stream, &bytes).await?;
        decode_trace_reply(&reply)
    }
}

pub(crate) fn ensure_trace_feature(features: &[String]) -> Result<(), CliError> {
    if features.iter().any(|f| f == SELECTION_TRACE_FEATURE) {
        return Ok(());
    }
    Err(CliError::Protocol(
        "daemon does not advertise selection_trace_v1; selection trace unsupported".into(),
    ))
}

pub(crate) fn decode_trace_reply(bytes: &[u8]) -> Result<Value, CliError> {
    match decode_message(bytes).map_err(|e| CliError::Protocol(e.to_string()))? {
        IpcMessage::SelectionTraceResponse(response) => Ok(response.trace),
        IpcMessage::Error { code, message } => Err(CliError::Protocol(format!(
            "server error {code}: {message}"
        ))),
        _ => Err(CliError::Protocol("Unexpected response type".into())),
    }
}

/// Parse advisory selection flags, including optional host policy limits.
pub fn parse_select_args(args: &[String]) -> Result<SelectArgs, String> {
    let flags = collect_flags(args)?;
    let task = flags.task.ok_or("--task is required")?;
    let mut request = SelectionTraceRequest::new(task)
        .with_preference(flags.preference.unwrap_or_default())
        .with_require_streaming(flags.streaming);
    if !flags.allowed.is_empty() {
        request = request.with_allowed(flags.allowed);
    }
    request.quality_floor_bps = flags.quality_floor_bps;
    request.max_model_memory_bytes = flags.max_model_memory_bytes;
    request.max_estimated_total_ms = flags.max_estimated_total_ms;
    request.validate().map_err(str::to_string)?;
    Ok(SelectArgs {
        request,
        json: flags.json,
    })
}

#[derive(Default)]
struct Flags {
    task: Option<InferenceTask>,
    preference: Option<DegradedModelPreference>,
    streaming: bool,
    allowed: Vec<String>,
    quality_floor_bps: Option<u16>,
    max_model_memory_bytes: Option<u64>,
    max_estimated_total_ms: Option<u64>,
    json: bool,
}

impl Flags {
    /// Apply one `--flag value` pair; a repeated single-use flag is refused.
    fn set(&mut self, flag: &str, value: &str) -> Result<(), String> {
        match flag {
            "--task" if self.task.is_none() => self.task = Some(wire_enum(value, flag)?),
            "--prefer-degraded" if self.preference.is_none() => {
                self.preference = Some(wire_enum(value, flag)?)
            }
            "--allow" => self.allowed.push(value.to_string()),
            "--quality-floor-bps" if self.quality_floor_bps.is_none() => {
                self.quality_floor_bps = Some(parse_number(value, flag)?);
            }
            "--max-model-memory-bytes" if self.max_model_memory_bytes.is_none() => {
                self.max_model_memory_bytes = Some(parse_number(value, flag)?);
            }
            "--max-estimated-total-ms" if self.max_estimated_total_ms.is_none() => {
                self.max_estimated_total_ms = Some(parse_number(value, flag)?);
            }
            _ => return Err(format!("unexpected or repeated argument: {flag}")),
        }
        Ok(())
    }
}

fn collect_flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        if flag == "--json" || flag == "--require-streaming" {
            flags.json |= flag == "--json";
            flags.streaming |= flag == "--require-streaming";
            i += 1;
            continue;
        }
        let value = args
            .get(i + 1)
            .ok_or_else(|| format!("unexpected or incomplete argument: {flag}"))?;
        flags.set(flag, value)?;
        i += 2;
    }
    Ok(flags)
}

/// Accept only unsigned decimal digits; range and overflow are checked by
/// the destination integer type and the existing wire-request validator.
fn parse_number<T: std::str::FromStr>(value: &str, flag: &str) -> Result<T, String> {
    let invalid = || format!("{flag}: expected an unsigned decimal integer");
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    value.parse().map_err(|_| invalid())
}

/// Parse a snake_case wire name with the protocol's own serde mapping.
fn wire_enum<T: serde::de::DeserializeOwned>(value: &str, flag: &str) -> Result<T, String> {
    serde_json::from_value(Value::String(value.to_string()))
        .map_err(|_| format!("{flag}: unknown value '{value}'"))
}

/// Run `models select`. Returns a process exit code.
pub async fn run(rest: &[String], socket_path: &str) -> i32 {
    let args = match parse_select_args(rest) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("models select: {e}\n{USAGE}");
            return 2;
        }
    };
    let client = CliIpcClient::new(socket_path.to_string());
    match client.send_selection_trace(args.request).await {
        Ok(trace) => print_trace(&trace, args.json),
        Err(e @ (CliError::ConnectionFailed(_) | CliError::Timeout)) => {
            eprintln!("Error connecting to GG-CORE server: {e}");
            eprintln!("Is the server running? Check GG_CORE_SOCKET_PATH.");
            3
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn print_trace(trace: &Value, json: bool) -> i32 {
    if !json {
        print!("{}", format_trace(trace));
        return 0;
    }
    match serde_json::to_string_pretty(trace) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("JSON encode error: {e}");
            1
        }
    }
}

/// Human-readable summary; `--json` carries the complete trace.
pub fn format_trace(trace: &Value) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "action: {} (advisory only)", trace["action"]);
    for a in trace["assessments"].as_array().into_iter().flatten() {
        let outcome = match a["refusal"].as_str() {
            Some(reason) => format!("refused: {reason}"),
            None => format!("eligible: ~{} ms", a["estimated_total_ms"]),
        };
        let _ = writeln!(out, "  {:<30} {outcome}", text(&a["model_id"]));
    }
    for e in trace["excluded"].as_array().into_iter().flatten() {
        let reason = text(&e["reason"]);
        let _ = writeln!(out, "  {:<30} excluded: {reason}", text(&e["model_id"]));
    }
    out
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

#[cfg(test)]
#[path = "models_select_cmd_tests.rs"]
mod tests;
