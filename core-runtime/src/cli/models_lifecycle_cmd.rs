// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Models CLI subcommands: load / unload (B-41, issue #106).
//!
//! Both operations mutate daemon state and therefore run over an
//! authenticated IPC connection (`CORE_AUTH_TOKEN`). Paths passed to `load`
//! are relative to the daemon's base path and validated server-side; the CLI
//! never gains filesystem authority.

use std::time::Duration;

use crate::cli::CliIpcClient;
use crate::ipc::protocol::{
    decode_message, encode_message, IpcMessage, ModelLoadRequest, ModelUnloadRequest,
};

/// Response budget for `models load`. The daemon answers only after it has
/// hashed the whole model file and the backend has loaded it, which for a
/// 0.5 GB GGUF already takes about the CLI's 5 s default on an 8-vCPU guest
/// (WS1 res-ws1-dedbe5d: the second reload timed out client-side while the
/// daemon was still loading). The budget must scale with model loading, not
/// with a control-plane round trip.
pub(crate) const LOAD_RESPONSE_TIMEOUT: Duration = Duration::from_secs(300);

/// Client used by `models load`: authenticated, with the load-sized budget.
pub(crate) fn load_client(socket_path: &str) -> CliIpcClient {
    CliIpcClient::new(socket_path.to_string()).with_timeout(LOAD_RESPONSE_TIMEOUT)
}

/// Usage line for `models load`.
pub const LOAD_USAGE: &str =
    "Usage: GG-CORE models load <path> [--id ID] [--artifact-manifest P --artifact-sha256 H]";

/// Parse `<path> [--id ID] [--artifact-manifest P --artifact-sha256 H]`.
/// The manifest path is base-path relative (validated by the daemon); the
/// pin must be complete and 64 lowercase hex characters.
pub fn parse_load_args(args: &[String]) -> Result<ModelLoadRequest, String> {
    let Some(path) = args.first().filter(|a| !a.starts_with("--")) else {
        return Err("missing <path>".into());
    };
    let mut request = ModelLoadRequest {
        path: path.clone(),
        ..Default::default()
    };
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--id" => &mut request.model_id,
            "--artifact-manifest" => &mut request.artifact_manifest,
            "--artifact-sha256" => &mut request.artifact_set_sha256,
            other => return Err(format!("unknown argument: {other}")),
        };
        let value = rest
            .next()
            .ok_or_else(|| format!("{flag} requires a value"))?;
        *slot = Some(value.clone());
    }
    request.artifact_pin().map_err(str::to_string)?;
    Ok(request)
}

/// Run `models load` from its arguments (after `load`). Exit 1 on a usage
/// error; otherwise as [`run_load_request`].
pub async fn run_load_args(socket_path: &str, args: &[String]) -> i32 {
    match parse_load_args(args) {
        Ok(request) => run_load_request(socket_path, request).await,
        Err(message) => {
            eprintln!("models load: {message}");
            eprintln!("{LOAD_USAGE}");
            1
        }
    }
}

/// Run `models load <path> [--id ID]`. Exit codes: 0 loaded, 1 load/auth
/// failure, 3 connection failure or no answer within `LOAD_RESPONSE_TIMEOUT`.
pub async fn run_load(socket_path: &str, path: &str, model_id: Option<String>) -> i32 {
    let request = ModelLoadRequest {
        path: path.to_string(),
        model_id,
        ..Default::default()
    };
    run_load_request(socket_path, request).await
}

/// Send one load request (optionally artifact-pinned); exit codes as
/// [`run_load`].
pub async fn run_load_request(socket_path: &str, request: ModelLoadRequest) -> i32 {
    let request = IpcMessage::ModelLoadRequest(request);
    let response = match send_authenticated(load_client(socket_path), &request).await {
        Ok(r) => r,
        Err(code) => return code,
    };
    match response {
        IpcMessage::ModelLoadResponse(r) if r.success => {
            println!(
                "Loaded model '{}' (handle {})",
                r.model_id.unwrap_or_default(),
                r.handle_id.unwrap_or_default()
            );
            0
        }
        IpcMessage::ModelLoadResponse(r) => {
            eprintln!(
                "Load failed: {}",
                r.error.unwrap_or_else(|| "unknown error".into())
            );
            1
        }
        other => unexpected(other),
    }
}

/// Run `models unload <id>`. Exit codes: 0 unloaded, 1 failure, 3 connection.
pub async fn run_unload(socket_path: &str, model_id: &str) -> i32 {
    let request = IpcMessage::ModelUnloadRequest(ModelUnloadRequest {
        model_id: model_id.to_string(),
    });
    let client = CliIpcClient::new(socket_path.to_string());
    let response = match send_authenticated(client, &request).await {
        Ok(r) => r,
        Err(code) => return code,
    };
    match response {
        IpcMessage::ModelUnloadResponse(r) if r.success => {
            println!("Unloaded model '{}'", r.model_id);
            0
        }
        IpcMessage::ModelUnloadResponse(r) => {
            eprintln!(
                "Unload failed for '{}': {}",
                r.model_id,
                r.error.unwrap_or_else(|| "unknown error".into())
            );
            1
        }
        other => unexpected(other),
    }
}

/// Encode, send over an authenticated connection, decode. `Err` carries the
/// exit code (1 protocol/auth, 3 connection/timeout).
async fn send_authenticated(client: CliIpcClient, message: &IpcMessage) -> Result<IpcMessage, i32> {
    let bytes = match encode_message(message) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Encode error: {}", e);
            return Err(1);
        }
    };
    let response_bytes = match client.send_receive_authenticated(&bytes).await {
        Ok(b) => b,
        Err(e @ (crate::cli::CliError::ConnectionFailed(_) | crate::cli::CliError::Timeout)) => {
            eprintln!("Error connecting to GG-CORE server: {}", e);
            eprintln!("Is the server running? Check GG_CORE_SOCKET_PATH.");
            return Err(3);
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            return Err(1);
        }
    };
    decode_message(&response_bytes).map_err(|e| {
        eprintln!("Protocol error: {}", e);
        1
    })
}

fn unexpected(message: IpcMessage) -> i32 {
    if let IpcMessage::Error { code, message } = message {
        eprintln!("Server error {}: {}", code, message);
    } else {
        eprintln!("Unexpected response type");
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (WS1 res-ws1-dedbe5d): `models load` must not inherit the
    /// 5 s control-plane budget, which a real 0.5 GB GGUF load exceeds.
    #[test]
    fn load_uses_load_sized_budget_not_control_plane_default() {
        let default = CliIpcClient::new("p".into()).timeout_duration;
        let load = load_client("p").timeout_duration;
        assert_eq!(load, LOAD_RESPONSE_TIMEOUT);
        assert!(load >= Duration::from_secs(60) && load > default * 10);
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn load_args_parse_id_and_a_complete_pin() {
        let sha = "ab".repeat(32);
        let args = argv(&[
            "models/a.gguf",
            "--artifact-manifest",
            "models/set.json",
            "--id",
            "a",
            "--artifact-sha256",
            sha.as_str(),
        ]);
        let request = parse_load_args(&args).unwrap();
        assert_eq!(request.path, "models/a.gguf");
        assert_eq!(request.model_id.as_deref(), Some("a"));
        assert_eq!(
            request.artifact_manifest.as_deref(),
            Some("models/set.json")
        );
        assert_eq!(request.artifact_set_sha256.as_deref(), Some(sha.as_str()));
        let plain = parse_load_args(&argv(&["models/a.gguf"])).unwrap();
        assert_eq!(plain.artifact_pin(), Ok(None));
    }

    #[test]
    fn load_args_refuse_half_pins_unknown_flags_and_missing_values() {
        for bad in [
            vec![],
            vec!["--id", "a"],
            vec!["models/a.gguf", "--artifact-manifest", "models/set.json"],
            vec![
                "models/a.gguf",
                "--artifact-sha256",
                "zz",
                "--artifact-manifest",
                "m",
            ],
            vec!["models/a.gguf", "--bogus", "x"],
            vec!["models/a.gguf", "--id"],
        ] {
            assert!(parse_load_args(&argv(&bad)).is_err(), "{bad:?}");
        }
    }
}
