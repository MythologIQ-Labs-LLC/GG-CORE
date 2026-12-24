//! Daemon GGUF settings to load settings (sidecar of `backend_dispatch.rs`).

use crate::engine::gguf::GgufConfig;

/// Map the already parsed daemon settings into actual model-load settings.
/// `workers` = contexts the caller's path can run at once (thread policy,
/// HOL plan Addendum A). Pure, so it is testable without a native fixture.
pub(super) fn gguf_load_config(env: &crate::config::GgufEnvConfig, workers: usize) -> GgufConfig {
    GgufConfig {
        n_ctx: env.n_ctx,
        n_threads: crate::engine::gguf::threads::per_context_for_host(env.n_threads, workers),
        n_gpu_layers: env.n_gpu_layers,
        flash_attn: env.flash_attn,
        moe_experts: env.moe_experts,
        kv_type: env.kv_type,
        prefix_cache: env.prefix_cache,
        ..GgufConfig::default()
    }
}
