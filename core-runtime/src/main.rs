//! GG-CORE Runtime entry point.
//!
//! Bootstraps the sandboxed inference engine with FIPS 140-3 self-tests,
//! configuration loading, IPC listener setup, and signal handling.

mod auth_boot;
mod chat_template;
mod cli_parser;
mod runtime_init;
mod sandbox_boot;
#[cfg(target_os = "linux")]
mod socket_volume_setup;
mod stop_signal;
mod version_info;

use std::process::ExitCode;

use gg_core::cli::{get_socket_path, run_health, run_liveness, run_readiness, run_status};
use gg_core::cli::{models_select_cmd as models_select, models_switch_cmd as models_switch};
use gg_core::security::fips_tests;
use gg_core::Runtime;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(|s| s.as_str()).unwrap_or("serve");

    match command {
        "serve" | "" => run_serve(&args).await,
        "health" => run_probe_command(&args, "health").await,
        "live" | "liveness" => run_probe_command(&args, "live").await,
        "ready" | "readiness" => run_probe_command(&args, "ready").await,
        "help" | "--help" | "-h" => {
            if let Some(sub) = args.get(2) {
                cli_parser::print_command_help(sub);
            } else {
                cli_parser::print_usage();
            }
            ExitCode::SUCCESS
        }
        "version" | "--version" | "-V" => {
            let json = args.get(2).map(|s| s.as_str()) == Some("--json");
            version_info::print_version(json);
            ExitCode::SUCCESS
        }
        "status" => {
            let sp = get_socket_path();
            let json = args.get(2).map(|s| s.as_str()) == Some("--json");
            ExitCode::from(run_status(&sp, json).await as u8)
        }
        "infer" => ExitCode::from(runtime_init::run_inference(&args).await as u8),
        "structured" => {
            let rest = args.get(2..).unwrap_or_default();
            ExitCode::from(gg_core::cli::structured_cmd::run(rest).await as u8)
        }
        "embed" | "classify" => {
            use gg_core::ipc::protocol_typed::TypedTask;
            let task = if command == "embed" {
                TypedTask::Embedding
            } else {
                TypedTask::TextClassification
            };
            let rest = args.get(2..).unwrap_or_default();
            ExitCode::from(gg_core::cli::typed_cmd::run_typed(task, rest).await as u8)
        }
        "verify" => {
            let rest = args.get(2..).unwrap_or_default();
            ExitCode::from(gg_core::cli::verify_cmd::run_verify(rest).await as u8)
        }
        #[cfg(target_os = "linux")]
        "prepare-k8s-socket-dir" => socket_volume_setup::cli_exit(&args),
        "models" => run_models_cmd(&args).await,
        "config" => run_config_cmd(&args).await,
        _ => {
            eprintln!("Unknown command: {}", command);
            cli_parser::print_usage();
            ExitCode::FAILURE
        }
    }
}

/// Strict daemon configuration (#182): an invalid or contradictory memory
/// limit aborts startup before auth, model preload, sandbox and IPC bind.
fn daemon_config() -> Option<(gg_core::RuntimeConfig, Option<usize>)> {
    match runtime_init::load_config() {
        Ok(resolved) => Some(resolved),
        Err(e) => {
            eprintln!("serve: invalid configuration: {e}");
            None
        }
    }
}

/// Optional operator per-request ceiling, set once before any preload or
/// serving (unset: requests are bounded only by GG_CORE_MAX_TOTAL_MEMORY).
fn install_per_call_ceiling(runtime: &Runtime, ceiling: Option<usize>) {
    if let Some(ceiling) = ceiling {
        let _ = runtime.resource_limits.set_per_call_ceiling(ceiling);
    }
}

async fn run_serve(args: &[String]) -> ExitCode {
    let preload = match runtime_init::parse_serve_models(args) {
        Ok(models) => models,
        Err(e) => {
            eprintln!("serve: {}", e);
            eprintln!("Usage: GG-CORE serve [--model <path>]... [--model-id <id>]...");
            return ExitCode::FAILURE;
        }
    };
    let sandbox_mode = match sandbox_boot::sandbox_mode_from_env() {
        Ok(mode) => mode,
        Err(e) => {
            eprintln!("serve: {}", e);
            return ExitCode::FAILURE;
        }
    };

    // #184: opt-in stop-stage trace (GG_CORE_STOP_TRACE=1), stderr only.
    if gg_core::telemetry::stop_trace::init_from_env() {
        eprintln!("Stop-stage trace: enabled (gg_core::stop JSON lines on stderr)");
    }
    if let Err(e) = fips_tests::run_power_on_self_tests() {
        eprintln!("FIPS self-test FAILED: {}", e);
        eprintln!("Cryptographic operations disabled. Aborting startup.");
        return ExitCode::FAILURE;
    }
    eprintln!("Cryptographic startup self-checks: PASSED (not FIPS-validated)");

    let Some((config, per_call_ceiling)) = daemon_config() else {
        return ExitCode::FAILURE;
    };
    // RC acceptance: fail secure on a missing credential (see auth_boot).
    match auth_boot::auth_policy(&config.auth_token) {
        Ok(policy) => eprintln!("{}", auth_boot::describe(policy, &config.auth_token)),
        Err(e) => {
            eprintln!("serve: {}", e);
            return ExitCode::FAILURE;
        }
    }
    let runtime = Runtime::new(config);
    install_per_call_ceiling(&runtime, per_call_ceiling);

    // B-41 (#106): fail-loud startup preload through the canonical load path.
    if let Err(e) = runtime_init::preload_models(&runtime, &preload).await {
        eprintln!("Startup preload FAILED: {}", e);
        return ExitCode::FAILURE;
    }

    // RC hardening (SECURITY.md Known Gap 1): apply the process sandbox after
    // preload (model files are mmapped already) and before the IPC server
    // starts. A requested sandbox that cannot apply aborts startup.
    match sandbox_boot::apply_daemon_sandbox(sandbox_mode, &runtime.config) {
        Ok(status) => eprintln!("{}", status),
        Err(e) => {
            eprintln!("Sandbox FAILED: {}", e);
            return ExitCode::FAILURE;
        }
    }

    match runtime_init::run_ipc_server(runtime).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Server error: {}", e);
            ExitCode::FAILURE
        }
    }
}

async fn run_probe_command(args: &[String], kind: &str) -> ExitCode {
    let rest = args.get(2..).unwrap_or_default();
    let options = match gg_core::cli::probe_args::parse_probe_args(rest, kind == "health") {
        Ok(options) => options,
        Err(message) => {
            eprintln!("probe usage error: {message}");
            return ExitCode::from(2);
        }
    };
    let code = match (kind, options.json) {
        ("health", true) => gg_core::cli::health::run_health_json(&options.socket).await,
        ("health", false) => run_health(&options.socket).await,
        ("live", false) => run_liveness(&options.socket).await,
        ("ready", false) => run_readiness(&options.socket).await,
        _ => 2,
    };
    ExitCode::from(code as u8)
}

async fn run_models_cmd(args: &[String]) -> ExitCode {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("list");
    let sp = get_socket_path();
    match sub {
        "list" => {
            let json = args.iter().skip(3).any(|a| a == "--json");
            ExitCode::from(gg_core::cli::models_cmd::run_list(&sp, json).await as u8)
        }
        "load" => {
            let Some(path) = args.get(3).filter(|a| !a.starts_with("--")) else {
                eprintln!("Usage: GG-CORE models load <path> [--id ID]");
                return ExitCode::FAILURE;
            };
            let model_id = args
                .windows(2)
                .skip(4)
                .find(|w| w[0] == "--id")
                .map(|w| w[1].clone());
            ExitCode::from(
                gg_core::cli::models_lifecycle_cmd::run_load(&sp, path, model_id).await as u8,
            )
        }
        "unload" => run_unload_cmd(args, &sp).await,
        "select" => ExitCode::from(models_select::run(&args[3..], &sp).await as u8),
        "switch" | "switch-status" | "switch-journal-archive" => {
            ExitCode::from(models_switch::run(sub, &args[3..], &sp).await as u8)
        }
        _ => {
            eprintln!("Unknown models subcommand: {}", sub);
            cli_parser::print_command_help("models");
            ExitCode::FAILURE
        }
    }
}

async fn run_config_cmd(args: &[String]) -> ExitCode {
    let sub = args.get(2).map(|s| s.as_str()).unwrap_or("show");
    match sub {
        "show" => ExitCode::from(gg_core::cli::config_cmd::try_show() as u8),
        "defaults" => {
            gg_core::cli::config_cmd::run_defaults();
            ExitCode::SUCCESS
        }
        "validate" => ExitCode::from(gg_core::cli::config_cmd::run_validate() as u8),
        _ => {
            eprintln!("Unknown config subcommand: {}", sub);
            cli_parser::print_command_help("config");
            ExitCode::FAILURE
        }
    }
}

/// `models unload <id> [--wait-ms N]`.
async fn run_unload_cmd(args: &[String], sp: &str) -> ExitCode {
    let Some(id) = args.get(3).filter(|a| !a.starts_with("--")) else {
        eprintln!("Usage: GG-CORE models unload <model-id> [--wait-ms N]");
        return ExitCode::FAILURE;
    };
    let code = match models_switch::flag_u64(args, "--wait-ms") {
        Ok(Some(ms)) => gg_core::cli::models_release_cmd::run_unload_with_wait(sp, id, ms).await,
        Ok(None) => gg_core::cli::models_lifecycle_cmd::run_unload(sp, id).await,
        Err(e) => {
            eprintln!("models unload: {e}");
            return ExitCode::FAILURE;
        }
    };
    ExitCode::from(code as u8)
}
