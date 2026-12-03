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
