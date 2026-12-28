//! Producer-owned compile-time identity for exact Git/Cargo consumers (#113).
//!
//! Pre-v1 additive API. A Git dependency reports its own source revision,
//! never the embedding application's GITHUB_SHA. A source archive without
//! Git metadata must supply GG_CORE_BUILD_COMMIT or report "unknown".
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("VERGEN_GIT_SHA");
pub const BUILD_DATE: &str = env!("VERGEN_BUILD_DATE");

const RUSTC: &str = env!("VERGEN_RUSTC_SEMVER");
const CUDA_ARCHITECTURES: &str = env!("GG_CORE_CUDA_ARCHITECTURES");

/// Internal CLI/test shim: compiled producer features, not runtime capability.
#[doc(hidden)]
pub fn compiled_features() -> Vec<&'static str> {
    let mut f = Vec::new();
    if cfg!(feature = "gguf") {
        f.push("gguf");
    }
    // These enable actual llama.cpp inference kernels; `cuda`/`metal`
    // below refer only to the separate device-management modules.
    if cfg!(feature = "gguf-cuda") {
        f.push("gguf-cuda");
    }
    if cfg!(feature = "gguf-metal") {
        f.push("gguf-metal");
    }
    if cfg!(feature = "onnx") {
        f.push("onnx");
    }
    if cfg!(feature = "ffi") {
        f.push("ffi");
    }
    if cfg!(feature = "python") {
        f.push("python");
    }
    if cfg!(feature = "advanced") {
        f.push("advanced");
    }
    if cfg!(feature = "cuda") {
        f.push("cuda");
    }
    if cfg!(feature = "metal") {
        f.push("metal");
    }
    f
}

// The same producer document serves both the CLI and the C entry point;
// field order preserves the existing CLI JSON contract.
#[derive(serde::Serialize)]
struct VersionDocument<'a> {
    name: &'a str,
    version: &'a str,
    commit: &'a str,
    build_date: &'a str,
    rust_version: &'a str,
    features: Vec<&'a str>,
    protocol_version: String,
    target: String,
    cuda_architectures: &'a str,
}

/// Internal CLI/FFI shim, not a separately supported embedded Rust API.
/// Report compiled producer identity, never the embedding application's state.
#[doc(hidden)]
pub fn version_json() -> Result<String, serde_json::Error> {
    serde_json::to_string(&VersionDocument {
        name: "GG-CORE",
        version: VERSION,
        commit: COMMIT,
        build_date: BUILD_DATE,
        rust_version: RUSTC,
        features: compiled_features(),
        protocol_version: format!("{:?}", crate::ipc::protocol_types::CURRENT_PROTOCOL_VERSION),
        target: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        cuda_architectures: CUDA_ARCHITECTURES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_identity_or_explicit_unknown() {
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(BUILD_DATE.len(), 10);
        assert!(COMMIT == "unknown" || COMMIT.len() == 40);
        if COMMIT != "unknown" {
            assert!(COMMIT.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}
