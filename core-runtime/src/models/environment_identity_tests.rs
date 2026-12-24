//! Environment identity: canonical, deterministic, sensitive to every
//! covered fact, and cached once.

use super::*;

#[test]
fn identity_is_versioned_deterministic_and_digest_matches_encoding() {
    let config = RuntimeConfig::default();
    let first = EnvironmentIdentity::detect("off", &config);
    let second = EnvironmentIdentity::detect("off", &config);
    assert_eq!(first, second, "same host, same facts");
    assert_eq!(first.schema_version, ENVIRONMENT_SCHEMA_VERSION);
    let features = &first.build.compiled_features;
    assert!(
        features.windows(2).all(|pair| pair[0] < pair[1]),
        "{features:?}"
    );
    let bytes = serde_json::to_vec(&first).unwrap();
    assert_eq!(first.sha256(), Some(hex::encode(Sha256::digest(bytes))));
    assert_eq!(first.sha256(), second.sha256());
}

#[test]
fn sandbox_mode_and_resource_config_change_the_digest() {
    let config = RuntimeConfig::default();
    let off = EnvironmentIdentity::detect("off", &config).sha256();
    let seccomp = EnvironmentIdentity::detect("seccomp", &config).sha256();
    assert_ne!(off, seccomp);
    let mut bigger = RuntimeConfig::default();
    bigger.resource_limits.max_total_memory += 1;
    assert_ne!(
        resource_config_sha256(&config),
        resource_config_sha256(&bigger)
    );
    let changed = EnvironmentIdentity::detect("off", &bigger).sha256();
    assert_ne!(off, changed);
}

#[cfg(any(unix, windows))]
#[test]
fn os_release_is_reported_without_a_host_name() {
    let release = os::os_release().expect("kernel release");
    assert!(!release.trim().is_empty());
    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        if !host.is_empty() {
            assert!(!release.contains(&host), "host name leaked: {release}");
        }
    }
}

#[test]
fn build_facts_name_the_target_and_locked_dependencies() {
    let build = build_facts();
    assert_ne!(build.target_triple, "unknown");
    assert!(build.target_triple.contains(std::env::consts::ARCH));
    assert!(build.locked_dependencies.contains("llama-cpp-sys-2="));
}

#[test]
fn first_initialisation_wins_and_is_cached() {
    let first = init_environment_identity("off", &RuntimeConfig::default());
    assert!(first.is_some_and(|d| d.len() == 64));
    assert_eq!(cached_environment_sha256(), first);
    let mut other = RuntimeConfig::default();
    other.max_context_length += 1;
    assert_eq!(init_environment_identity("enforce", &other), first);
    assert!(cached_environment_identity().is_some());
}

#[test]
fn accelerator_facts_are_deterministic_sorted_and_path_free() {
    let first = AcceleratorFacts::detect();
    assert_eq!(first, AcceleratorFacts::detect(), "boot facts are stable");
    assert!(!first.cuda_driver.is_empty());
    assert!(!first.native_modules_probe.is_empty());
    let modules = &first.native_modules;
    assert!(modules.windows(2).all(|pair| pair[0] <= pair[1]));
    for module in modules {
        assert!(gpu::modules::of_interest(&module.file_name), "{module:?}");
        assert!(!module.file_name.contains(['/', '\\']), "{module:?}");
    }
    #[cfg(not(feature = "cuda"))]
    assert!(
        first.cuda_driver == "not-loaded"
            || first.cuda_driver == "unavailable"
            || first.cuda_driver == "refused"
            || first.cuda_driver == "unsupported-os"
            || first.cuda_driver.contains('.'),
        "{}",
        first.cuda_driver
    );
}

#[test]
fn driver_versions_use_the_cuda_encoding() {
    assert_eq!(gpu::format_driver_version(12090), "12.9");
    assert_eq!(gpu::format_driver_version(13000), "13.0");
    assert_eq!(gpu::format_driver_version(11080), "11.8");
}

#[test]
fn module_filter_covers_inference_and_cuda_libraries_only() {
    for name in [
        "ggml.dll",
        "ggml-cuda.dll",
        "llama.dll",
        "onnxruntime.dll",
        "nvcuda.dll",
        "cudart64_12.dll",
        "cublasLt64_12.dll",
        "libggml-base.so",
        "libllama.so.0",
        "libcuda.so.1",
        "libcudart.so.12",
        "libonnxruntime.1.20.dylib",
    ] {
        assert!(gpu::modules::of_interest(name), "{name}");
    }
    for name in [
        "kernel32.dll",
        "libc.so.6",
        "gg-core.exe",
        "ggml.txt",
        "libcudnn.so.9",
        "llama.gguf",
    ] {
        assert!(!gpu::modules::of_interest(name), "{name}");
    }
}

#[test]
fn proc_maps_paths_keep_spaces_and_skip_anonymous_mappings() {
    let maps = "\
7f00-7f01 r-xp 00000000 08:01 1234       /usr/lib/libllama.so\n\
7f01-7f02 rw-p 00000000 00:00 0 \n\
7f02-7f03 r--p 00001000 08:01 99         /opt/my models/libggml.so (deleted)\n\
7ffd-7ffe rw-p 00000000 00:00 0          [stack]\n";
    let paths = gpu::modules::maps_paths(maps);
    assert_eq!(
        paths,
        vec![
            std::path::PathBuf::from("/usr/lib/libllama.so"),
            std::path::PathBuf::from("/opt/my models/libggml.so (deleted)"),
        ]
    );
}

#[test]
fn summarize_hashes_named_files_and_drops_others() {
    let dir = tempfile::tempdir().expect("temp dir");
    let lib = dir.path().join("libggml-test.so");
    std::fs::write(&lib, b"not really a library").unwrap();
    let other = dir.path().join("notes.txt");
    std::fs::write(&other, b"x").unwrap();
    let missing = dir.path().join("llama-missing.dll");
    let modules = gpu::modules::summarize([lib.clone(), other, missing, lib]);
    assert_eq!(modules.len(), 2, "{modules:?}");
    let hashed = modules
        .iter()
        .find(|m| m.file_name == "libggml-test.so")
        .unwrap();
    assert_eq!(hashed.bytes, Some(20));
    assert_eq!(
        hashed.sha256.as_deref(),
        Some(hex::encode(Sha256::digest(b"not really a library")).as_str())
    );
    let absent = modules
        .iter()
        .find(|m| m.file_name == "llama-missing.dll")
        .unwrap();
    assert_eq!((absent.bytes, absent.sha256.as_deref()), (None, None));
}

#[test]
fn build_facts_record_the_cuda_architecture_setting() {
    let build = build_facts();
    if cfg!(feature = "gguf-cuda") {
        assert_ne!(build.cuda_architectures, "not-compiled");
    } else {
        assert_eq!(build.cuda_architectures, "not-compiled");
    }
}
