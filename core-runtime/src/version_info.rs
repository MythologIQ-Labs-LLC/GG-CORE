//! `version` command: exact runtime version and build provenance.
//!
//! The plain form (`GG-CORE <semver>`) is a stable one-line contract that
//! the release workflow checks byte-for-byte. `--json` adds what a consumer
//! needs to bind a binary to a source revision and a capability set.

use gg_core::build_identity::VERSION;

#[cfg(test)]
use gg_core::build_identity::{compiled_features, COMMIT};

/// JSON provenance document (stable keys; additive changes only).
fn version_json() -> String {
    // Serialization of this fixed, string-only producer document is infallible
    // in normal operation; the C boundary handles errors explicitly.
    gg_core::build_identity::version_json().expect("serialize producer build identity")
}

/// Print the version line, or the JSON document with `--json`.
pub fn print_version(json: bool) {
    if json {
        println!("{}", version_json());
    } else {
        println!("GG-CORE {}", VERSION);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_json_is_well_formed_and_carries_provenance() {
        let doc: serde_json::Value = serde_json::from_str(&version_json()).unwrap();
        assert_eq!(doc["version"], VERSION);
        assert_eq!(doc["name"], "GG-CORE");
        assert_eq!(doc["commit"], COMMIT);
        assert!(COMMIT.len() == 40 || COMMIT == "unknown");
        assert!(doc["features"].is_array());
        assert_eq!(doc["protocol_version"], "V1");
        assert!(doc["target"].as_str().unwrap().contains('-'));
        assert_eq!(
            doc["cuda_architectures"],
            env!("GG_CORE_CUDA_ARCHITECTURES")
        );
        assert_eq!(
            version_json(),
            gg_core::build_identity::version_json().unwrap()
        );
    }

    #[test]
    fn version_json_preserves_legacy_compact_bytes() {
        let names: Vec<String> = [
            ("gguf", cfg!(feature = "gguf")),
            ("gguf-cuda", cfg!(feature = "gguf-cuda")),
            ("gguf-metal", cfg!(feature = "gguf-metal")),
            ("onnx", cfg!(feature = "onnx")),
            ("ffi", cfg!(feature = "ffi")),
            ("python", cfg!(feature = "python")),
            ("advanced", cfg!(feature = "advanced")),
            ("cuda", cfg!(feature = "cuda")),
            ("metal", cfg!(feature = "metal")),
        ]
        .iter()
        .filter(|(_, enabled)| *enabled)
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
        let expected = format!(
            concat!(
                "{{\"name\":\"GG-CORE\",\"version\":\"{}\",\"commit\":\"{}\",",
                "\"build_date\":\"{}\",\"rust_version\":\"{}\",\"features\":[{}],",
                "\"protocol_version\":\"{:?}\",\"target\":\"{}-{}\",",
                "\"cuda_architectures\":\"{}\"}}"
            ),
            env!("CARGO_PKG_VERSION"),
            env!("VERGEN_GIT_SHA"),
            env!("VERGEN_BUILD_DATE"),
            env!("VERGEN_RUSTC_SEMVER"),
            names.join(","),
            gg_core::ipc::protocol_types::CURRENT_PROTOCOL_VERSION,
            std::env::consts::OS,
            std::env::consts::ARCH,
            env!("GG_CORE_CUDA_ARCHITECTURES"),
        );
        assert_eq!(version_json(), expected);
    }

    #[test]
    fn native_gguf_accelerator_features_are_reported_distinctly() {
        let compiled = compiled_features();
        assert_eq!(compiled.contains(&"gguf-cuda"), cfg!(feature = "gguf-cuda"));
        assert_eq!(
            compiled.contains(&"gguf-metal"),
            cfg!(feature = "gguf-metal")
        );
        // The device-management feature is not a native llama.cpp inference
        // feature, and neither should be silently inferred from the other.
        assert_eq!(compiled.contains(&"cuda"), cfg!(feature = "cuda"));
        assert_eq!(compiled.contains(&"metal"), cfg!(feature = "metal"));
        let json: serde_json::Value = serde_json::from_str(&version_json()).unwrap();
        assert_eq!(
            json["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f.as_str() == Some("gguf-cuda")),
            cfg!(feature = "gguf-cuda")
        );
        assert_eq!(
            json["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f.as_str() == Some("gguf-metal")),
            cfg!(feature = "gguf-metal")
        );
    }

    #[test]
    fn gguf_feature_is_reported_when_compiled() {
        assert_eq!(
            compiled_features().contains(&"gguf"),
            cfg!(feature = "gguf")
        );
    }
}
