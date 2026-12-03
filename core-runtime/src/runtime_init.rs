//! Runtime initialization and IPC server setup for GG-CORE.

use gg_core::cli::get_socket_path;
use gg_core::config as gg_config;
use gg_core::engine::InferenceParams;
use gg_core::ipc::server;
use gg_core::shutdown::ShutdownResult;
use gg_core::{Runtime, RuntimeConfig};

use crate::chat_template::{format_prompt, ChatTemplate};
use gg_core::cli::CliIpcClient;

/// Load runtime config + per-call ceiling; an invalid memory limit is an
/// error, never a relaxed limit (#182). Readiness requires a loaded model
/// (B-41, #106); liveness stays unconditional.
pub fn load_config() -> Result<(RuntimeConfig, Option<usize>), gg_config::ConfigError> {
    let env = gg_config::try_load()?;
    let runtime = RuntimeConfig {
        base_path: env.base_path,
        auth_token: env.auth_token,
        session_timeout: env.session_timeout,
        max_context_length: env.max_context_length,
        health: gg_core::health::HealthConfig {
            require_model_loaded: true,
            ..Default::default()
        },
        request_queue: env.request_queue,
        resource_limits: env.resource_limits,
        batch: env.batch,
        shutdown_timeout: env.shutdown_timeout,
        connections: env.connections,
        ipc_server: env.ipc_server,
        ..Default::default()
    };
    Ok((runtime, env.per_call_ceiling))
}

/// Environment variable naming comma-separated model paths to preload.
pub const PRELOAD_MODELS_ENV: &str = "GG_CORE_PRELOAD_MODELS";

/// Parse `serve` arguments: repeatable `--model <path>` with optional
/// positionally-paired `--model-id <id>`; falls back to the
/// `GG_CORE_PRELOAD_MODELS` env var (comma-separated paths) when no
/// `--model` flags are given.
pub fn parse_serve_models(args: &[String]) -> Result<Vec<(String, Option<String>)>, String> {
    let mut paths: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                let v = args.get(i + 1).ok_or("Missing value for --model")?;
                paths.push(v.clone());
                i += 2;
            }
            "--model-id" => {
                let v = args.get(i + 1).ok_or("Missing value for --model-id")?;
                ids.push(v.clone());
                i += 2;
            }
            other => return Err(format!("Unknown serve argument: {}", other)),
        }
    }
    if ids.len() > paths.len() {
        return Err("More --model-id values than --model paths".to_string());
    }
    if paths.is_empty() {
        if let Ok(env_paths) = std::env::var(PRELOAD_MODELS_ENV) {
            paths = env_paths
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
        }
    }
    let mut ids = ids.into_iter().map(Some).collect::<Vec<_>>();
    ids.resize(paths.len(), None);
    Ok(paths.into_iter().zip(ids).collect())
}

/// Preload models at startup via the canonical load path. Fail-loud: the first
/// failure aborts startup. GGUF threads split per worker loop (Addendum A).
pub async fn preload_models(
    runtime: &Runtime,
    models: &[(String, Option<String>)],
) -> Result<(), String> {
    runtime.restore_switch_journal(); // WS2: durable switch journal, before the sandbox
    let workers = gg_core::memory::ResourceLimits::worker_loops(Some(&runtime.resource_limits));
    let (loader, lifecycle) = (&runtime.model_loader, &runtime.model_lifecycle);
    let wait = std::time::Duration::from_secs(30);
    for (path, id) in models {
        let op = gg_core::models::load_model_operated;
        match op(lifecycle, loader, path, id.clone(), workers, wait).await {
            Ok(loaded) => eprintln!(
                "Preloaded model '{}' (handle {})",
                loaded.model_id, loaded.handle_id
            ),
            Err(e) => return Err(format!("preload of '{}' failed: {}", path, e)),
        }
    }
    Ok(())
}

/// Default `infer` request deadline (ms) when `--timeout-ms` is not given.
const DEFAULT_INFER_TIMEOUT_MS: u64 = 300_000;
/// Extra client wait beyond the request deadline for the daemon's answer.
const INFER_CLIENT_GRACE_MS: u64 = 10_000;

/// Run the inference CLI command.
pub async fn run_inference(args: &[String]) -> i32 {
    let mut model_id = String::new();
    let mut prompt = String::new();
    let mut max_tokens = 256usize;
    let mut stream = false;
    let mut chat_template: Option<ChatTemplate> = None;
    let mut system_message: Option<String> = None;
    // The daemon enforces this deadline; the client waits a little longer so
    // the daemon's explicit `deadline_exceeded` arrives instead of a client
    // read timeout. The old fixed 5 s read timeout failed long prompts.
    let mut timeout_ms = DEFAULT_INFER_TIMEOUT_MS;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--model" => {
                if i + 1 < args.len() {
                    model_id = args[i + 1].clone();
                    i += 2;
                } else {
                    eprintln!("Missing value for --model");
                    return 1;
                }
            }
            "--prompt" => {
                if i + 1 < args.len() {
                    prompt = args[i + 1].clone();
                    i += 2;
                } else {
                    eprintln!("Missing value for --prompt");
                    return 1;
                }
            }
            "--max-tokens" => {
                if i + 1 < args.len() {
                    max_tokens = args[i + 1].parse().unwrap_or(256);
                    i += 2;
                } else {
                    eprintln!("Missing value for --max-tokens");
                    return 1;
                }
            }
            "--stream" => {
                stream = true;
                i += 1;
            }
            "--chat-template" => {
                if chat_template.is_some() {
                    eprintln!("--chat-template may only be provided once");
                    return 1;
                }
                let Some(name) = args.get(i + 1) else {
                    eprintln!("--chat-template requires a model template identifier");
                    return 1;
                };
                match ChatTemplate::parse(name) {
                    Ok(template) => chat_template = Some(template),
                    Err(message) => {
                        eprintln!("--chat-template: {}", message);
                        return 1;
                    }
                }
                i += 2;
            }
            "--system" => {
                if system_message.is_some() {
                    eprintln!("--system may only be provided once");
                    return 1;
                }
                let Some(value) = args.get(i + 1) else {
                    eprintln!("--system requires a message");
                    return 1;
                };
                system_message = Some(value.clone());
                i += 2;
            }
            "--timeout-ms" => match args.get(i + 1).and_then(|v| v.parse::<u64>().ok()) {
                Some(ms) if ms > 0 => {
                    timeout_ms = ms;
                    i += 2;
                }
                _ => {
                    eprintln!("--timeout-ms requires a positive integer");
                    return 1;
                }
            },
            _ => {
                eprintln!("Unknown argument: {}", args[i]);
                return 1;
            }
        }
    }

    if model_id.is_empty() || prompt.is_empty() {
        eprintln!(
            "Usage: GG-CORE infer --model <MODEL> --prompt <PROMPT> [--max-tokens N] [--stream] [--timeout-ms MS] [--chat-template ID] [--system TEXT]"
        );
        return 1;
    }

    // Explicit chat-template opt-in. Raw completions stay unchanged for
    // compatibility with the frozen runtime and unrelated model families.
    // The daemon still performs all auth, ingress/egress and resource checks.
    let prompt = match format_prompt(
        chat_template.unwrap_or(ChatTemplate::Raw),
        &prompt,
        system_message.as_deref(),
    ) {
        Ok(formatted) => formatted,
        Err(message) => {
            eprintln!("infer: {}", message);
            return 1;
        }
    };

    let socket_path = get_socket_path();
    let client = CliIpcClient::new(socket_path).with_timeout(std::time::Duration::from_millis(
        timeout_ms.saturating_add(INFER_CLIENT_GRACE_MS),
    ));
    let params = InferenceParams {
        max_tokens,
        timeout_ms: Some(timeout_ms),
        ..Default::default()
    };

    let result = if stream {
        client
            .send_streaming_inference(&model_id, &prompt, &params)
            .await
    } else {
        client.send_inference(&model_id, &prompt, &params).await
    };

    match result {
        Ok(output) => {
            if !stream {
                println!("{}", output);
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            1
        }
    }
}

// The listener must be observed alongside Ctrl+C. Otherwise an occupied
// Unix socket or failed Windows pipe bind can leave a daemon with no IPC
// endpoint waiting indefinitely for a signal, appearing to be running.
enum ServeStop {
    Signal(std::io::Result<()>),
    Listener(Result<Result<(), server::ServerError>, tokio::task::JoinError>),
}

async fn await_serve_stop<F>(
    server_handle: &mut tokio::task::JoinHandle<Result<(), server::ServerError>>,
    signal: F,
) -> ServeStop
where
    F: std::future::Future<Output = std::io::Result<()>>,
{
    tokio::select! {
        biased;
        result = &mut *server_handle => ServeStop::Listener(result),
        result = signal => ServeStop::Signal(result),
    }
}

/// Run the IPC server with the given runtime.
pub async fn run_ipc_server(runtime: Runtime) -> Result<(), Box<dyn std::error::Error>> {
    let socket_path = get_socket_path();
    let worker_shutdown = tokio_util::sync::CancellationToken::new();
    // #50: operator-only adaptive tiers; off unless GG_CORE_ADAPTIVE_POLICY enables them.
    let _adaptive = runtime.start_adaptive(worker_shutdown.clone())?;
    let handler = std::sync::Arc::new(runtime.ipc_handler);
    let connections = runtime.connections;
    let shutdown = runtime.shutdown;
    let shutdown_timeout = runtime.config.shutdown_timeout;
    let ipc_config = runtime.config.ipc_server.clone();

    let worker_handle = gg_core::scheduler::spawn_worker_with_registry(
        runtime.request_queue.clone(),
        runtime.inference_engine.clone(),
        Some(runtime.model_lifecycle.clone()),
        Some(runtime.model_registry.clone()),
        Some(runtime.resource_limits.clone()),
        Some(runtime.security.clone()),
        worker_shutdown.clone(),
    );

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    let mut server_handle = tokio::spawn(server::run_server(
        socket_path,
        handler,
        connections,
        shutdown_rx,
        ipc_config,
    ));

    // A bind/listener failure is a startup failure, not a healthy daemon
    // waiting for Ctrl+C. In both exit paths, drain and stop the worker.
    let stop = await_serve_stop(&mut server_handle, crate::stop_signal::wait()).await;
    match &stop {
        ServeStop::Signal(Ok(())) => eprintln!("Shutdown signal received, draining..."),
        ServeStop::Signal(Err(e)) => eprintln!("Shutdown signal error: {e}"),
        ServeStop::Listener(Ok(Err(e))) => eprintln!("IPC listener failed: {e}"),
        ServeStop::Listener(Ok(Ok(()))) => eprintln!("IPC listener exited unexpectedly"),
        ServeStop::Listener(Err(e)) => eprintln!("IPC listener task failed: {e}"),
    }
    let _ = shutdown_tx.send(true);

    match shutdown.initiate(shutdown_timeout).await {
        ShutdownResult::Complete => eprintln!("Shutdown complete"),
        ShutdownResult::Timeout { remaining } => {
            eprintln!("Shutdown timeout, {} requests remaining", remaining);
        }
    }

    worker_shutdown.cancel();
    runtime.request_queue.wake();
    let _ = worker_handle.await;

    match stop {
        ServeStop::Signal(signal) => {
            // Also check the listener's final result. A signal does not make
            // an independently failing listener a successful serve session.
            let server_result = server_handle.await;
            signal?;
            server_result??;
            Ok(())
        }
        ServeStop::Listener(result) => {
            result??;
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "IPC listener exited before a shutdown signal",
            )
            .into())
        }
    }
}

#[cfg(test)]
#[path = "runtime_init_tests.rs"]
mod tests;
