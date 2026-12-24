//! Argument parsing for `models switch` / `models switch-status` (sidecar of
//! `models_switch_cmd.rs`). Hand-parsed like the rest of the CLI (no clap).
//! There is deliberately no release-policy option (S9).

use super::DEFAULT_SWITCH_WAIT_MS;
use crate::ipc::protocol::{ModelSwitchStatusRequest, MAX_SWITCH_WAIT_MS};
use crate::ipc::protocol_artifact_pin::artifact_pin;
use crate::models::model_ops::ArtifactPin;

/// Longest `switch-status --wait-ms` (15 minutes).
pub const MAX_STATUS_WAIT_MS: u64 = 900_000;

const SWITCH_USAGE: &str = "usage: models switch <from_id> <expected_handle> <to_path> <to_id> \
                            [--wait-ms N] [--operation-id HEX64] [--artifact-manifest P --artifact-sha256 H]";
const SWITCH_FLAGS: &[&str] = &[
    "--wait-ms",
    "--operation-id",
    "--artifact-manifest",
    "--artifact-sha256",
];
const STATUS_USAGE: &str = "usage: models switch-status <operation_id> [--wait-ms N]";

/// Parsed `models switch` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchArgs {
    pub from_id: String,
    pub expected_handle: u64,
    pub to_path: String,
    pub to_id: String,
    pub wait_ms: u64,
    pub operation_id: Option<String>,
    /// Optional target artifact-set pin (both flags or neither).
    pub artifact_pin: Option<ArtifactPin>,
}

/// Parsed `models switch-status` arguments (`wait_ms` 0: one lookup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusArgs {
    pub operation_id: String,
    pub wait_ms: u64,
}

/// Parse `--name <u64>` from `args`; `Ok(None)` when the flag is absent.
pub fn flag_u64(args: &[String], name: &str) -> Result<Option<u64>, String> {
    let Some(i) = args.iter().position(|a| a == name) else {
        return Ok(None);
    };
    let value = args
        .get(i + 1)
        .ok_or_else(|| format!("{name} needs a value"))?;
    value
        .parse()
        .map(Some)
        .map_err(|_| format!("{name} must be a non-negative integer, got '{value}'"))
}

type Split<'a> = (Vec<&'a str>, Vec<(&'a str, &'a str)>);

/// Positionals and `--flag value` pairs; unknown or repeated flags fail.
fn split<'a>(rest: &'a [String], known: &[&str]) -> Result<Split<'a>, String> {
    let (mut positionals, mut flags) = (Vec::new(), Vec::<(&str, &str)>::new());
    let mut iter = rest.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        if !arg.starts_with("--") {
            positionals.push(arg);
            continue;
        }
        if !known.contains(&arg) {
            return Err(format!("unknown option '{arg}'"));
        }
        if flags.iter().any(|(name, _)| *name == arg) {
            return Err(format!("{arg} given more than once"));
        }
        let value = iter.next().ok_or_else(|| format!("{arg} needs a value"))?;
        flags.push((arg, value));
    }
    Ok((positionals, flags))
}

fn flag<'a>(flags: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    flags.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

fn number(name: &str, value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("{name} must be a non-negative integer, got '{value}'"))
}

/// The operation ID format the daemon accepts: 64 lowercase hex characters.
pub fn validate_operation_id(id: &str) -> Result<(), String> {
    ModelSwitchStatusRequest::new(id.to_string())
        .validate()
        .map_err(str::to_string)
}

/// A fresh, unpredictable operation ID: 32 bytes from the OS CSPRNG.
pub fn generate_operation_id() -> String {
    use rand::{RngCore, TryRngCore};
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng
        .unwrap_err()
        .fill_bytes(bytes.as_mut_slice());
    hex::encode(bytes)
}

/// `<from_id> <expected_handle> <to_path> <to_id> [--wait-ms N] [--operation-id HEX64]`.
pub fn parse_switch_args(rest: &[String]) -> Result<SwitchArgs, String> {
    let (positionals, flags) = split(rest, SWITCH_FLAGS)?;
    let &[from_id, handle, to_path, to_id] = positionals.as_slice() else {
        return Err(SWITCH_USAGE.into());
    };
    let expected_handle = number("expected_handle", handle)?;
    if expected_handle == 0 {
        return Err("expected_handle must be a non-zero handle ID from 'models list'".into());
    }
    let wait_ms = match flag(&flags, "--wait-ms") {
        Some(value) => number("--wait-ms", value)?,
        None => DEFAULT_SWITCH_WAIT_MS,
    };
    if !(1..=MAX_SWITCH_WAIT_MS).contains(&wait_ms) {
        return Err(format!("--wait-ms must be 1..={MAX_SWITCH_WAIT_MS}"));
    }
    let operation_id = flag(&flags, "--operation-id")
        .map(|id| validate_operation_id(id).map(|()| id.to_string()))
        .transpose()?;
    let manifest = flag(&flags, "--artifact-manifest");
    let artifact_pin = artifact_pin(manifest, flag(&flags, "--artifact-sha256"))?;
    Ok(SwitchArgs {
        from_id: from_id.into(),
        expected_handle,
        to_path: to_path.into(),
        to_id: to_id.into(),
        wait_ms,
        operation_id,
        artifact_pin,
    })
}

/// `<operation_id> [--wait-ms N]`.
pub fn parse_status_args(rest: &[String]) -> Result<StatusArgs, String> {
    let (positionals, flags) = split(rest, &["--wait-ms"])?;
    let &[operation_id] = positionals.as_slice() else {
        return Err(STATUS_USAGE.into());
    };
    validate_operation_id(operation_id)?;
    let wait_ms = match flag(&flags, "--wait-ms") {
        Some(value) => number("--wait-ms", value)?,
        None => 0,
    };
    if wait_ms > MAX_STATUS_WAIT_MS {
        return Err(format!("--wait-ms must be at most {MAX_STATUS_WAIT_MS}"));
    }
    Ok(StatusArgs {
        operation_id: operation_id.into(),
        wait_ms,
    })
}
