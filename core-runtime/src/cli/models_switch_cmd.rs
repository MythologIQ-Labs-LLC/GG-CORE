// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! `models switch` / `models switch-status`: authenticated cold model switch
//! (#137 / #153, WS2).
//!
//! Both run over authenticated IPC (`CORE_AUTH_TOKEN`). `to_path` is relative
//! to the daemon's base path and validated server-side; the CLI never gains
//! filesystem authority. The daemon runs the switch detached, so the CLI
//! prints the operation ID *before* sending (an operator can poll it after a
//! disconnect) and then polls status on fresh authenticated sessions, within
//! a bounded total time, until the phase is no longer `running`.
//!
//! Exit codes: 0 `loaded_unverified`; 1 `refused`, or a protocol/auth error;
//! 3 connection failure, or still `running` when the client stopped waiting;
//! 4 `release_pending`; 5 `rolled_back_unverified`; 6 `rollback_failed`;
//! 7 `unknown`. The release policy is not selectable (S9, owner decision
//! 2026-12-02): the daemon fences new requests to the source, drains the
//! in-flight ones within the wait, then unloads it; if they do not drain in
//! time the switch is refused and the source keeps serving.

use std::time::Duration;

use crate::ipc::protocol::{
    IpcMessage, ModelSwitchPhase, ModelSwitchRequest, ModelSwitchStatusRequest,
    ModelSwitchStatusResponse, MAX_SWITCH_WAIT_MS,
};

#[path = "models_switch_args.rs"]
mod args;
#[path = "models_switch_poll.rs"]
mod poll;
pub use args::{
    flag_u64, generate_operation_id, parse_status_args, parse_switch_args, validate_operation_id,
    StatusArgs, SwitchArgs,
};

/// Default release wait when `--wait-ms` is absent.
pub const DEFAULT_SWITCH_WAIT_MS: u64 = 30_000;

/// Exit code for a switch phase (see the module docs).
pub fn phase_exit_code(phase: ModelSwitchPhase) -> i32 {
    match phase {
        ModelSwitchPhase::LoadedUnverified => 0,
        ModelSwitchPhase::Refused => 1,
        ModelSwitchPhase::Running => 3,
        ModelSwitchPhase::ReleasePending => 4,
        ModelSwitchPhase::RolledBackUnverified => 5,
        ModelSwitchPhase::RollbackFailed => 6,
        ModelSwitchPhase::Unknown => 7,
    }
}

/// Wire name of a phase (as the protocol serializes it).
pub fn phase_name(phase: ModelSwitchPhase) -> &'static str {
    match phase {
        ModelSwitchPhase::Running => "running",
        ModelSwitchPhase::Refused => "refused",
        ModelSwitchPhase::ReleasePending => "release_pending",
        ModelSwitchPhase::LoadedUnverified => "loaded_unverified",
        ModelSwitchPhase::RolledBackUnverified => "rolled_back_unverified",
        ModelSwitchPhase::RollbackFailed => "rollback_failed",
        ModelSwitchPhase::Unknown => "unknown",
    }
}

/// Dispatch `models switch ...`, `models switch-status ...` and the offline
/// `models switch-journal-archive`; `rest` is the
/// argument list after the subcommand.
pub async fn run(subcommand: &str, rest: &[String], socket_path: &str) -> i32 {
    let message = match subcommand {
        "switch-journal-archive" => return super::models_journal_cmd::run_archive(rest),
        "switch" => match parse_switch_args(rest) {
            Ok(args) => return run_switch(socket_path, args).await,
            Err(message) => message,
        },
        _ => match parse_status_args(rest) {
            Ok(args) => return run_status(socket_path, args).await,
            Err(message) => message,
        },
    };
    eprintln!("models {subcommand}: {message}");
    eprintln!("Run 'GG-CORE help models' for usage.");
    1
}

/// `models switch`: send once, then poll until terminal or out of time.
async fn run_switch(socket_path: &str, args: SwitchArgs) -> i32 {
    let operation_id = args.operation_id.unwrap_or_else(generate_operation_id);
    // Printed before sending, so a disconnected operator can still poll.
    println!("operation_id: {operation_id}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let mut switch = ModelSwitchRequest::new(
        operation_id.clone(),
        args.from_id,
        args.expected_handle,
        args.to_path,
        args.to_id,
        args.wait_ms,
    );
    if let Some(pin) = args.artifact_pin {
        switch = switch.with_artifact_pin(pin.manifest_path, pin.sha256);
    }
    let request = IpcMessage::ModelSwitchRequest(switch);
    let first = match poll::exchange(socket_path, &request).await {
        Ok(message) => message,
        Err(code) => return code,
    };
    let status = match poll::status_of(first, &operation_id) {
        Ok(status) => status,
        Err(code) => return code,
    };
    let budget = switch_poll_budget(args.wait_ms);
    report(poll::until_terminal(socket_path, status, budget).await)
}

/// `models switch-status`: one lookup, or poll up to `--wait-ms`.
async fn run_status(socket_path: &str, args: StatusArgs) -> i32 {
    let request = IpcMessage::ModelSwitchStatusRequest(ModelSwitchStatusRequest::new(
        args.operation_id.clone(),
    ));
    let first = match poll::exchange(socket_path, &request).await {
        Ok(message) => message,
        Err(code) => return code,
    };
    let status = match poll::status_of(first, &args.operation_id) {
        Ok(status) => status,
        Err(code) => return code,
    };
    let budget = Duration::from_millis(args.wait_ms);
    report(poll::until_terminal(socket_path, status, budget).await)
}

/// Total client wait for a switch: the wait three times (drain A, release
/// A, and release B on a rollback) plus two model loads (B, then A on a
/// rollback) and slack.
pub fn switch_poll_budget(wait_ms: u64) -> Duration {
    let load = crate::cli::models_lifecycle_cmd::LOAD_RESPONSE_TIMEOUT;
    let wait = Duration::from_millis(wait_ms.min(MAX_SWITCH_WAIT_MS));
    wait * 3 + load * 2 + Duration::from_secs(30)
}

/// Print the status and return its exit code; `Err` is already a code.
fn report(outcome: Result<ModelSwitchStatusResponse, i32>) -> i32 {
    let status = match outcome {
        Ok(status) => status,
        Err(code) => return code,
    };
    println!("phase: {}", phase_name(status.phase));
    println!("ready: {}", status.ready);
    if let Some(handle) = status.to_handle {
        println!("to_handle: {handle}");
    }
    if let Some(backend) = &status.to_backend {
        println!("to_backend: {backend}");
    }
    if let Some(caps) = &status.to_capabilities {
        println!("to_capabilities: {}", caps.join(","));
    }
    if let Some(detail) = &status.detail {
        println!("detail: {detail}");
    }
    if status.phase == ModelSwitchPhase::Running {
        eprintln!(
            "still running when the client stopped waiting; poll again with \
             'models switch-status {}'",
            status.operation_id
        );
    }
    phase_exit_code(status.phase)
}

#[cfg(test)]
#[path = "models_switch_cmd_tests.rs"]
mod tests;
