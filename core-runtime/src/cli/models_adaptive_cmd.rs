// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! `models adaptive-status [--json]`: read the daemon's adaptive tier
//! selection status (#50 gap 6) over an authenticated connection. Read-only:
//! the frame cannot enable, steer or trigger a switch.
//!
//! The request is the fixed frame `{"type":"adaptive_status_request"}`, sent
//! only after the handshake advertises `adaptive_status_v1`.

use serde_json::Value;

use super::{CliError, CliIpcClient};
use crate::ipc::protocol_adaptive_types::{AdaptiveStatusResponse, ADAPTIVE_STATUS_FEATURE};

const USAGE: &str = "Usage: GG-CORE models adaptive-status [--json]";
const REQUEST: &[u8] = br#"{"type":"adaptive_status_request"}"#;

/// Refuse a daemon that does not advertise the feature (it would answer
/// the unknown frame with an error).
pub(crate) fn ensure_adaptive_feature(features: &[String]) -> Result<(), CliError> {
    if features.iter().any(|f| f == ADAPTIVE_STATUS_FEATURE) {
        return Ok(());
    }
    Err(CliError::Protocol(
        "daemon does not advertise adaptive_status_v1; adaptive status unsupported".into(),
    ))
}

/// The status body of an `adaptive_status_response`; an `error` reply or
/// any other frame is an error.
pub(crate) fn decode_adaptive_reply(bytes: &[u8]) -> Result<AdaptiveStatusResponse, CliError> {
    let protocol = CliError::Protocol;
    let value: Value = serde_json::from_slice(bytes).map_err(|e| protocol(e.to_string()))?;
    match value.get("type").and_then(Value::as_str) {
        Some("adaptive_status_response") => {
            serde_json::from_value(value).map_err(|e| protocol(e.to_string()))
        }
        Some("error") => Err(protocol(format!(
            "server error {}: {}",
            value["code"],
            value["message"].as_str().unwrap_or("")
        ))),
        _ => Err(protocol("Unexpected response type".into())),
    }
}

impl CliIpcClient {
    /// Authenticate, check the feature, then read the adaptive status.
    pub async fn adaptive_status(&self) -> Result<AdaptiveStatusResponse, CliError> {
        let mut stream = self.connect_authenticated().await?;
        let features = self.handshake_features_on(&mut stream).await?;
        ensure_adaptive_feature(&features)?;
        let reply = self.exchange_data(&mut stream, REQUEST).await?;
        decode_adaptive_reply(&reply)
    }
}

/// Human-readable status lines.
pub fn format_status(s: &AdaptiveStatusResponse) -> String {
    let or_none = |v: &Option<String>| v.clone().unwrap_or_else(|| "(none)".into());
    let last = s.last_switch.as_ref().map_or("(none)".to_string(), |l| {
        let cause = s
            .last_switch_cause
            .map_or(String::new(), |c| format!(" (cause: {})", c.as_str()));
        let trigger = s
            .last_switch_trigger
            .map_or(String::new(), |t| format!(" (trigger: {})", t.as_str()));
        format!(
            "{} -> {} at unix_ms {}{cause}{trigger}",
            l.to_tier, l.outcome, l.at_unix_ms
        )
    });
    let state = if s.enabled { "enabled" } else { "disabled" };
    format!(
        "adaptive:           {state}\ntiers:              {}\ncurrent tier:       {}\n\
         last decision:      {}\nlast switch:        {last}\ncooldown remaining: {} ms{}",
        s.tiers.join(", "),
        or_none(&s.current_tier),
        or_none(&s.last_decision),
        s.cooldown_remaining_ms,
        memory_lines(s)
    )
}

/// One line per memory reading the daemon reported; nothing otherwise.
fn memory_lines(s: &AdaptiveStatusResponse) -> String {
    let rows = [
        ("host available:    ", s.host_available_bytes, "bytes"),
        ("device free:       ", s.device_free_bytes, "bytes"),
        ("memory low for:    ", s.memory_low_ms, "ms"),
    ];
    rows.iter()
        .filter_map(|(label, value, unit)| Some(format!("\n{label} {} {unit}", (*value)?)))
        .collect()
}

/// Run `models adaptive-status [--json]`. Exit codes: 0 status read, 1
/// error reply, auth/protocol failure or missing feature, 2 usage, 3
/// connection failure.
pub async fn run(args: &[String], socket_path: &str) -> i32 {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let client = CliIpcClient::new(socket_path.to_string());
    match client.adaptive_status().await {
        Ok(status) if json => match serde_json::to_string_pretty(&status) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("Error: {e}");
                return 1;
            }
        },
        Ok(status) => println!("{}", format_status(&status)),
        Err(e @ (CliError::ConnectionFailed(_) | CliError::Timeout)) => {
            eprintln!("Error connecting to GG-CORE server: {e}");
            return 3;
        }
        Err(e) => {
            eprintln!("Error: {e}");
            return 1;
        }
    }
    0
}

#[cfg(test)]
#[path = "models_adaptive_cmd_tests.rs"]
mod tests;
