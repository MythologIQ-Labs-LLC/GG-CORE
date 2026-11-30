//! IPC exchange and bounded status polling for `models switch` (sidecar of
//! `models_switch_cmd.rs`). Every exchange uses a fresh authenticated
//! session, so a dropped connection never loses the operation: its ID is
//! the reconnect capability.

use std::time::{Duration, Instant};

use crate::cli::{CliError, CliIpcClient};
use crate::ipc::protocol::{
    decode_message, encode_message, IpcMessage, ModelSwitchPhase, ModelSwitchStatusRequest,
    ModelSwitchStatusResponse,
};

/// Pause between status lookups.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Consecutive connection failures tolerated while polling.
const MAX_CONNECT_FAILURES: u32 = 5;

/// One request on a fresh authenticated session. `Err` is the exit code:
/// 1 protocol or authentication failure, 3 connection failure or timeout.
pub(super) async fn exchange(socket_path: &str, message: &IpcMessage) -> Result<IpcMessage, i32> {
    let bytes = encode_message(message).map_err(|e| {
        eprintln!("Encode error: {e}");
        1
    })?;
    let client = CliIpcClient::new(socket_path.to_string());
    match client.send_receive_authenticated(&bytes).await {
        Ok(reply) => decode_message(&reply).map_err(|e| {
            eprintln!("Protocol error: {e}");
            1
        }),
        Err(e @ (CliError::ConnectionFailed(_) | CliError::Timeout)) => {
            eprintln!("Error connecting to GG-CORE server: {e}");
            eprintln!("Is the server running? Check GG_CORE_SOCKET_PATH.");
            Err(3)
        }
        Err(e) => {
            eprintln!("Error: {e}");
            Err(1)
        }
    }
}

/// The switch status in `message`, only if it names `operation_id`.
pub(super) fn status_of(
    message: IpcMessage,
    operation_id: &str,
) -> Result<ModelSwitchStatusResponse, i32> {
    match message {
        IpcMessage::ModelSwitchResponse(status) | IpcMessage::ModelSwitchStatusResponse(status)
            if status.operation_id == operation_id =>
        {
            Ok(status)
        }
        IpcMessage::ModelSwitchResponse(_) | IpcMessage::ModelSwitchStatusResponse(_) => {
            eprintln!("Switch status names a different operation; refusing it");
            Err(1)
        }
        IpcMessage::Error { code, message } => {
            eprintln!("Server error {code}: {message}");
            Err(1)
        }
        _ => {
            eprintln!("Unexpected response type");
            Err(1)
        }
    }
}

/// Poll until the phase is not `running` or `budget` is spent; a still
/// running status is returned as is (the caller maps it to exit 3).
pub(super) async fn until_terminal(
    socket_path: &str,
    mut status: ModelSwitchStatusResponse,
    budget: Duration,
) -> Result<ModelSwitchStatusResponse, i32> {
    let deadline = Instant::now() + budget;
    let operation_id = status.operation_id.clone();
    let lookup = ModelSwitchStatusRequest::new(operation_id.clone());
    let request = IpcMessage::ModelSwitchStatusRequest(lookup);
    let mut failures = 0;
    while status.phase == ModelSwitchPhase::Running && Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        tokio::time::sleep(POLL_INTERVAL.min(left)).await;
        match exchange(socket_path, &request).await {
            Ok(reply) => {
                status = status_of(reply, &operation_id)?;
                failures = 0;
            }
            Err(3) if failures + 1 < MAX_CONNECT_FAILURES => failures += 1,
            Err(code) => return Err(code),
        }
    }
    Ok(status)
}
