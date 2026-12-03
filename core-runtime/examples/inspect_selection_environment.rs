//! Emit a local hardware observation and separately hash a nominated runtime.
//! The two digests are partial evidence only, not runtime/environment pins.

use std::path::Path;
use std::process::ExitCode;

use gg_core::models::accelerator_observation::AcceleratorObservation;
use gg_core::models::hardware_observation::HardwareObservation;
use gg_core::models::integrity::{check_identity_unchanged, hash_file};

fn inspect() -> Result<serde_json::Value, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let probe_accelerators = args.len() == 2 && args[1] == "--probe-accelerators";
    if args.len() != 1 && !probe_accelerators {
        return Err(
            "usage: inspect_selection_environment RUNTIME_EXECUTABLE [--probe-accelerators]".into(),
        );
    }
    let executable = Path::new(&args[0]);
    let (digest, identity) =
        hash_file(executable).map_err(|_| "cannot hash nominated runtime executable")?;
    check_identity_unchanged(executable, &identity)
        .map_err(|_| "nominated executable changed during observation")?;
    let observation = HardwareObservation::detect();
    let observation_sha256 = observation
        .observation_sha256()
        .map_err(|e| e.to_string())?;
    let accelerator_observation = probe_accelerators.then(AcceleratorObservation::probe);
    Ok(serde_json::json!({
        "schema_version": 1,
        "hardware_observation": observation,
        "hardware_observation_sha256": observation_sha256,
        "nominated_executable_sha256": digest,
        "accelerator_observation": accelerator_observation,
        "complete_environment_identity": false,
        "complete_runtime_identity": false
    }))
}

fn main() -> ExitCode {
    match inspect()
        .and_then(|value| serde_json::to_string_pretty(&value).map_err(|e| e.to_string()))
    {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
