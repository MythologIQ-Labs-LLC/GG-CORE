//! Environment identity (#50 gap 5): one canonical, versioned description
//! of the environment evidence was measured in, hashed to
//! `environment_sha256` for exact `EvidenceKey` matching.
//!
//! Covered: exact target triple, compiled features, locked native/inference
//! dependency versions, rustc, the compiled CUDA architecture list, OS
//! kernel release, CPU vendor/signature and usable SIMD features
//! (`HardwareObservation`), compiled accelerator paths, the CUDA driver API
//! version and digests of loaded native inference/accelerator modules
//! (`environment_identity_gpu.rs`), the daemon sandbox mode, and a digest
//! of the effective resource config. Not covered: GPU device inventory and
//! VRAM, the CUDA driver version when no `cuda` feature is compiled and the
//! driver is not already loaded (`not-loaded`), native modules loaded after
//! boot (for example a driver llama.cpp opens at first model load on a
//! daemon that was not GPU-configured at boot), and macOS module digests.
//! The accelerator availability probe (`accelerator_availability.rs`) runs
//! at most once at daemon boot, only when GPU offload is configured, before
//! this identity is recorded; never on a request, and in-process callers
//! stay unknown. A layers>0 daemon without a preloaded model therefore now
//! records the loaded CUDA driver here.
//! Computed once at daemon boot, before the syscall
//! filter (`uname`, `RtlGetVersion`, CPUID, `/proc/self/maps`, module file
//! reads), and cached; request paths only read the cache. The selection trace emits only the digest, never these fields
//! (it must not disclose the CPU architecture).

use std::sync::OnceLock;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::hardware_observation::HardwareObservation;
use crate::RuntimeConfig;

#[path = "environment_identity_gpu.rs"]
mod gpu;
#[cfg(windows)]
pub(crate) use gpu::modules::is_system32_module;
#[path = "environment_os.rs"]
mod os;

pub use gpu::{AcceleratorFacts, NativeModule};

/// 2: adds `build.cuda_architectures` and `accelerators`.
pub const ENVIRONMENT_SCHEMA_VERSION: u16 = 2;

/// Build-time facts (see `build_locked_deps.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BuildFacts {
    pub target_triple: &'static str,
    pub compiled_features: Vec<&'static str>,
    pub locked_dependencies: &'static str,
    pub rustc: &'static str,
    pub cuda_path_compiled: bool,
    pub metal_path_compiled: bool,
    /// `CMAKE_CUDA_ARCHITECTURES` for gguf-cuda builds (`build_cuda_archs.rs`).
    pub cuda_architectures: &'static str,
}

/// Facts only the daemon entry point knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BootFacts {
    pub sandbox_mode: String,
    pub resource_config_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct EnvironmentIdentity {
    pub schema_version: u16,
    pub build: BuildFacts,
    pub os_release: Option<String>,
    pub cpu: HardwareObservation,
    pub accelerators: AcceleratorFacts,
    pub boot: BootFacts,
}

impl EnvironmentIdentity {
    /// Probe the host now (boot only: see the module documentation).
    pub fn detect(sandbox_mode: &str, config: &RuntimeConfig) -> Self {
        Self {
            schema_version: ENVIRONMENT_SCHEMA_VERSION,
            build: build_facts(),
            os_release: os::os_release(),
            cpu: HardwareObservation::detect(),
            accelerators: AcceleratorFacts::detect(),
            boot: BootFacts {
                sandbox_mode: sandbox_mode.to_string(),
                resource_config_sha256: resource_config_sha256(config),
            },
        }
    }

    /// SHA-256 of the compact JSON encoding (struct field order is fixed,
    /// feature lists are in a fixed order, so the encoding is canonical).
    pub fn sha256(&self) -> Option<String> {
        let bytes = serde_json::to_vec(self).ok()?;
        Some(hex::encode(Sha256::digest(bytes)))
    }
}

fn build_facts() -> BuildFacts {
    BuildFacts {
        target_triple: option_env!("GG_CORE_TARGET_TRIPLE").unwrap_or("unknown"),
        compiled_features: compiled_features(),
        locked_dependencies: option_env!("GG_CORE_LOCKED_DEPS").unwrap_or("unknown"),
        rustc: option_env!("VERGEN_RUSTC_SEMVER").unwrap_or("unknown"),
        cuda_path_compiled: cfg!(feature = "gguf-cuda"),
        metal_path_compiled: cfg!(all(feature = "gguf-metal", target_os = "macos")),
        cuda_architectures: option_env!("GG_CORE_CUDA_ARCHITECTURES").unwrap_or("unknown"),
    }
}

/// Compiled Cargo features that change what the runtime can execute.
fn compiled_features() -> Vec<&'static str> {
    [
        ("advanced", cfg!(feature = "advanced")),
        ("cuda", cfg!(feature = "cuda")),
        ("ffi", cfg!(feature = "ffi")),
        ("gguf", cfg!(feature = "gguf")),
        ("gguf-cuda", cfg!(feature = "gguf-cuda")),
        ("gguf-metal", cfg!(feature = "gguf-metal")),
        ("metal", cfg!(feature = "metal")),
        ("onnx", cfg!(feature = "onnx")),
        ("python", cfg!(feature = "python")),
    ]
    .into_iter()
    .filter_map(|(name, on)| on.then_some(name))
    .collect()
}

/// Canonical resource configuration that bounds measured behaviour.
#[derive(Serialize)]
struct ResourceConfigFacts {
    max_memory_per_call: usize,
    max_total_memory: usize,
    max_concurrent: usize,
    max_context_length: usize,
    queue_max_pending: usize,
    queue_max_context_tokens: usize,
}

/// Digest of the effective resource configuration (no paths, no secrets).
pub fn resource_config_sha256(config: &RuntimeConfig) -> String {
    let facts = ResourceConfigFacts {
        max_memory_per_call: config.resource_limits.max_memory_per_call,
        max_total_memory: config.resource_limits.max_total_memory,
        max_concurrent: config.resource_limits.max_concurrent,
        max_context_length: config.max_context_length,
        queue_max_pending: config.request_queue.max_pending,
        queue_max_context_tokens: config.request_queue.max_context_tokens,
    };
    let bytes = serde_json::to_vec(&facts).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}

struct Computed {
    identity: EnvironmentIdentity,
    sha256: Option<String>,
}

static ENVIRONMENT: OnceLock<Computed> = OnceLock::new();

/// Compute and cache the environment identity once (daemon boot, before
/// the syscall filter). Later calls return the first result unchanged.
pub fn init_environment_identity(
    sandbox_mode: &str,
    config: &RuntimeConfig,
) -> Option<&'static str> {
    ENVIRONMENT
        .get_or_init(|| {
            let identity = EnvironmentIdentity::detect(sandbox_mode, config);
            let sha256 = identity.sha256();
            Computed { identity, sha256 }
        })
        .sha256
        .as_deref()
}

/// The cached digest if the daemon computed it; never computes.
pub fn cached_environment_sha256() -> Option<&'static str> {
    ENVIRONMENT.get().and_then(|c| c.sha256.as_deref())
}

/// The cached identity (operator diagnostics); never computes.
pub fn cached_environment_identity() -> Option<&'static EnvironmentIdentity> {
    ENVIRONMENT.get().map(|c| &c.identity)
}

#[cfg(test)]
#[path = "environment_identity_tests.rs"]
mod tests;
