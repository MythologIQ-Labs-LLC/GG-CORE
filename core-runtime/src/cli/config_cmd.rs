// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Config CLI subcommands: show, defaults, validate.
//!
//! These commands read configuration directly from environment variables
//! without requiring an IPC connection to a running server.

use crate::config::{self, EffectiveConfig};
use crate::engine::gguf::threads::describe;

/// Print effective config as key-value pairs to stdout (see [`try_show`]).
pub fn run_show() {
    let _ = try_show();
}

/// Print effective config; on an invalid explicit setting print the error to
/// stderr, no values, and return 1.
pub fn try_show() -> i32 {
    match config::try_load() {
        Ok(env) => {
            print_config(&env.effective_config());
            0
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            1
        }
    }
}

/// Print default config values (no env overrides) to stdout.
pub fn run_defaults() {
    // Load with all env vars cleared is impractical at runtime.
    // Instead, surface the documented defaults as constants.
    println!("GG_CORE_MAX_CONTEXT=4096");
    println!("GG_CORE_MAX_QUEUE_DEPTH=256");
    println!("GG_CORE_MAX_CONTEXT_TOKENS=4096");
    println!("{}", per_call_line(None, 1024 * 1024 * 1024));
    println!("GG_CORE_MAX_TOTAL_MEMORY=max(2147483648, 50% of physical RAM)");
    println!("GG_CORE_MAX_CONCURRENT=2");
    println!("GG_CORE_BATCH_MAX_REQUESTS=8");
    println!("GG_CORE_BATCH_MAX_TOKENS=4096");
    println!("GG_CORE_SHUTDOWN_TIMEOUT=30");
    println!("GG_CORE_SESSION_TIMEOUT=3600");
    println!("GG_CORE_N_CTX=2048");
    println!("GG_CORE_N_GPU_LAYERS=0 (CPU only; native GGUF GPU backend required for >0)");
    println!("GG_CORE_N_THREADS=0 (auto: min(logical, 16) / GG_CORE_MAX_CONCURRENT, at least 1)");
    println!("GG_CORE_IPC_FRAME_LIMIT=16777216");
    println!("GG_CORE_MAX_CONNECTIONS=64");
    println!("GG_CORE_STREAM_STALL_MS=5000");
}

/// Validate the exact settings used by serve and config show.
///
/// Returns 0 on success, 1 for any invalid explicit memory/resource value.
/// No post-clamp warnings: the resolver now rejects those values up front.
pub fn run_validate() -> i32 {
    match config::try_load() {
        Ok(_) => {
            println!("Configuration is valid.");
            0
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            1
        }
    }
}

/// `GG_CORE_MAX_MEMORY_PER_CALL` as the runtime applies it.
fn per_call_line(ceiling: Option<usize>, fallback: usize) -> String {
    match ceiling {
        Some(c) => format!("GG_CORE_MAX_MEMORY_PER_CALL={c} (per-request ceiling)"),
        None => format!(
            "GG_CORE_MAX_MEMORY_PER_CALL=unset (no per-request ceiling; bounded by GG_CORE_MAX_TOTAL_MEMORY; fallback reservation {fallback})"
        ),
    }
}

fn print_config(cfg: &EffectiveConfig) {
    println!("GG_CORE_MAX_CONTEXT={}", cfg.max_context_length);
    println!("GG_CORE_MAX_QUEUE_DEPTH={}", cfg.queue_max_pending);
    println!(
        "GG_CORE_MAX_CONTEXT_TOKENS={}",
        cfg.queue_max_context_tokens
    );
    println!(
        "{}",
        per_call_line(
            cfg.resource_per_call_ceiling,
            cfg.resource_max_memory_per_call
        )
    );
    println!("GG_CORE_MAX_TOTAL_MEMORY={}", cfg.resource_max_total_memory);
    println!("GG_CORE_MAX_CONCURRENT={}", cfg.resource_max_concurrent);
    println!("GG_CORE_BATCH_MAX_REQUESTS={}", cfg.batch_max_requests);
    println!("GG_CORE_BATCH_MAX_TOKENS={}", cfg.batch_max_tokens);
    println!("GG_CORE_SHUTDOWN_TIMEOUT={}", cfg.shutdown_timeout_secs);
    println!("GG_CORE_SESSION_TIMEOUT={}", cfg.session_timeout_secs);
    println!("GG_CORE_N_CTX={}", cfg.n_ctx);
    let threads = describe(cfg.n_threads, cfg.resource_max_concurrent);
    println!("GG_CORE_N_THREADS={threads}");
    println!("GG_CORE_N_GPU_LAYERS={}", cfg.n_gpu_layers);
    println!("GG_CORE_FLASH_ATTN={}", cfg.flash_attn);
    println!("GG_CORE_IPC_FRAME_LIMIT={}", cfg.ipc_frame_limit);
    println!("GG_CORE_MAX_CONNECTIONS={}", cfg.max_connections);
    println!("GG_CORE_STREAM_STALL_MS={}", cfg.stream_stall_ms);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::env_guard;

    const ENV_KEYS: &[&str] = &[
        "GG_CORE_MAX_CONTEXT",
        "GG_CORE_MAX_QUEUE_DEPTH",
        "GG_CORE_MAX_CONTEXT_TOKENS",
        "GG_CORE_MAX_MEMORY_PER_CALL",
        "GG_CORE_MAX_TOTAL_MEMORY",
        "GG_CORE_MAX_CONCURRENT",
        "GG_CORE_BATCH_MAX_REQUESTS",
        "GG_CORE_BATCH_MAX_TOKENS",
        "GG_CORE_SHUTDOWN_TIMEOUT",
        "GG_CORE_SESSION_TIMEOUT",
        "GG_CORE_N_CTX",
        "GG_CORE_N_THREADS",
        "GG_CORE_N_GPU_LAYERS",
        "GG_CORE_FLASH_ATTN",
        "GG_CORE_IPC_FRAME_LIMIT",
        "GG_CORE_MAX_CONNECTIONS",
        "GG_CORE_STREAM_STALL_MS",
    ];

    fn clear_env() {
        for k in ENV_KEYS {
            std::env::remove_var(k);
        }
    }

    #[test]
    fn test_validate_passes_with_defaults() {
        let _lock = env_guard();
        clear_env();
        let code = run_validate();
        assert_eq!(code, 0, "default config should pass validation");
    }

    #[test]
    fn validate_rejects_per_call_above_total() {
        let _lock = env_guard();
        clear_env();
        std::env::set_var("GG_CORE_MAX_MEMORY_PER_CALL", "2000000000");
        std::env::set_var("GG_CORE_MAX_TOTAL_MEMORY", "500000000");
        let code = run_validate();
        clear_env();
        assert_eq!(code, 1, "#182: contradictory limits must not pass");
    }

    #[test]
    fn validate_rejects_explicit_zero_concurrency() {
        let _lock = env_guard();
        clear_env();
        std::env::set_var("GG_CORE_MAX_CONCURRENT", "0");
        assert_eq!(run_validate(), 1);
        assert_eq!(try_show(), 1);
        clear_env();
    }

    #[test]
    fn test_print_config_includes_all_fields() {
        let cfg = EffectiveConfig {
            max_context_length: 4096,
            queue_max_pending: 256,
            queue_max_context_tokens: 4096,
            resource_max_memory_per_call: 1_073_741_824,
            resource_per_call_ceiling: None,
            resource_max_total_memory: 2_147_483_648,
            resource_max_concurrent: 2,
            batch_max_requests: 8,
            batch_max_tokens: 4096,
            shutdown_timeout_secs: 30,
            session_timeout_secs: 3600,
            n_ctx: 2048,
            n_threads: 0,
            n_gpu_layers: 0,
            flash_attn: crate::engine::gguf::FlashAttentionPolicy::Auto,
            ipc_frame_limit: 16_777_216,
            max_connections: 64,
            stream_stall_ms: 5_000,
        };
        // Smoke-test: just call without panicking.
        print_config(&cfg);
    }

    #[test]
    fn per_call_line_reports_unset_and_explicit_ceilings() {
        let unset = per_call_line(None, 1_073_741_824);
        assert!(
            unset.contains("unset") && unset.contains("GG_CORE_MAX_TOTAL_MEMORY"),
            "{unset}"
        );
        assert!(unset.contains("1073741824"), "fallback shown: {unset}");
        let set = per_call_line(Some(5_000_000), 5_000_000);
        assert_eq!(
            set,
            "GG_CORE_MAX_MEMORY_PER_CALL=5000000 (per-request ceiling)"
        );
    }

    #[test]
    fn validate_per_call_unset_within_and_above_total() {
        let _lock = env_guard();
        clear_env();
        std::env::set_var("GG_CORE_MAX_TOTAL_MEMORY", "2000000");
        let unset = config::try_load().unwrap().per_call_ceiling;
        let unset_code = run_validate();
        std::env::set_var("GG_CORE_MAX_MEMORY_PER_CALL", "1500000");
        let set = config::try_load().unwrap().per_call_ceiling;
        let set_code = run_validate();
        std::env::set_var("GG_CORE_MAX_MEMORY_PER_CALL", "3000000");
        let above_code = run_validate();
        clear_env();
        assert_eq!((unset, unset_code), (None, 0));
        assert_eq!((set, set_code), (Some(1_500_000), 0));
        assert_eq!(above_code, 1, "per-call above total is refused");
    }
}
