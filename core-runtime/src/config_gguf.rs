//! GGUF environment settings (`GG_CORE_N_CTX`, `GG_CORE_N_THREADS`,
//! `GG_CORE_N_GPU_LAYERS`, `GG_CORE_FLASH_ATTN`), split from `config.rs`.
//! GPU-only keys (`GG_CORE_MOE_EXPERTS`) live in the `config_gpu.rs` sidecar;
//! the optimization keys live in `config_gguf_opt.rs`.
//!
//! Strict like every resource setting (#194): an invalid explicit value fails
//! the load, never substitutes a default.

use std::ffi::OsStr;

use super::memory::ConfigError;
use super::resource::{self, ResourceConfigError};
use crate::engine::gguf::{FlashAttentionPolicy, KvCacheKind, MoeExpertPlacement, SpeculativeMode};

#[path = "config_gpu.rs"]
mod gpu;
#[path = "config_gguf_opt.rs"]
mod opt;

const FLASH_VAR: &str = "GG_CORE_FLASH_ATTN";

/// GGUF-specific configuration loaded from env.
#[derive(Debug, Clone)]
pub struct GgufEnvConfig {
    pub n_ctx: u32,
    pub n_threads: u32,
    /// Explicit GPU layer offload; zero means CPU-only.
    pub n_gpu_layers: u32,
    /// llama.cpp flash-attention policy; `on` requires GPU layer offload.
    pub flash_attn: FlashAttentionPolicy,
    /// Routed MoE expert placement (`GG_CORE_MOE_EXPERTS`); `cpu` requires
    /// gguf-cuda and GPU layer offload.
    pub moe_experts: MoeExpertPlacement,
    /// `GG_CORE_KV_TYPE` (default f16).
    pub kv_type: KvCacheKind,
    /// `GG_CORE_PREFIX_CACHE` (default off).
    pub prefix_cache: bool,
    /// `GG_CORE_SPECULATIVE` (default off; `mtp` is refused at load).
    pub speculative: SpeculativeMode,
}

impl Default for GgufEnvConfig {
    fn default() -> Self {
        Self {
            n_ctx: 2048,
            n_threads: 0,
            n_gpu_layers: 0,
            flash_attn: FlashAttentionPolicy::Auto,
            moe_experts: MoeExpertPlacement::Gpu,
            kv_type: KvCacheKind::F16,
            prefix_cache: false,
            speculative: SpeculativeMode::Off,
        }
    }
}

/// Pure strict parse: absent is `auto`; present must be `auto`, `on` or `off`
/// exactly, and `on` is refused without GPU layer offload.
pub(crate) fn parse_flash_attn(
    raw: Option<&OsStr>,
    n_gpu_layers: u32,
) -> Result<FlashAttentionPolicy, ResourceConfigError> {
    let Some(raw) = raw else {
        return Ok(FlashAttentionPolicy::Auto);
    };
    let policy =
        raw.to_str()
            .and_then(FlashAttentionPolicy::parse)
            .ok_or(ResourceConfigError::Invalid {
                var: FLASH_VAR,
                expected: "auto, on or off",
            })?;
    policy
        .validate(n_gpu_layers)
        .map_err(|_| ResourceConfigError::OutOfRange {
            var: FLASH_VAR,
            expected: "auto or off unless GG_CORE_N_GPU_LAYERS > 0",
        })?;
    Ok(policy)
}

fn load_gpu_layers() -> Result<u32, ConfigError> {
    let n_gpu_layers = resource::from_env(
        "GG_CORE_N_GPU_LAYERS",
        0u32,
        0,
        i32::MAX as u32,
        "decimal integer in 0..=2147483647",
    )?;
    // A requested GPU offload is never silently ignored by a CPU-only build.
    if n_gpu_layers > 0
        && !cfg!(any(
            feature = "gguf-cuda",
            all(feature = "gguf-metal", target_os = "macos")
        ))
    {
        return Err(ConfigError::Resource(ResourceConfigError::OutOfRange {
            var: "GG_CORE_N_GPU_LAYERS",
            expected: "0 unless GGUF CUDA/Metal inference is compiled for this platform",
        }));
    }
    Ok(n_gpu_layers)
}

/// Fallible GGUF settings, also used by the daemon's common resolver.
pub(crate) fn load_gguf_config() -> Result<GgufEnvConfig, ConfigError> {
    let n_gpu_layers = load_gpu_layers()?;
    let flash_attn = parse_flash_attn(std::env::var_os(FLASH_VAR).as_deref(), n_gpu_layers)?;
    let moe_experts = gpu::load_moe_experts(n_gpu_layers)?;
    let kv_type = opt::parse_kv_type(std::env::var_os(opt::KV_TYPE_VAR).as_deref(), flash_attn)?;
    let prefix_cache = opt::parse_prefix_cache(std::env::var_os(opt::PREFIX_VAR).as_deref())?;
    let speculative = opt::parse_speculative(std::env::var_os(opt::SPEC_VAR).as_deref())?;
    opt::validate_speculative(&speculative)?;
    Ok(GgufEnvConfig {
        n_ctx: resource::from_env(
            "GG_CORE_N_CTX",
            2048u32,
            128,
            u32::MAX,
            "decimal u32 >= 128",
        )?,
        n_threads: resource::from_env(
            "GG_CORE_N_THREADS",
            0u32,
            0,
            i32::MAX as u32,
            "decimal integer in 0..=2147483647 (0 = auto)",
        )?,
        n_gpu_layers,
        flash_attn,
        moe_experts,
        kv_type,
        prefix_cache,
        speculative,
    })
}

#[cfg(test)]
#[path = "config_gguf_tests.rs"]
mod tests;
