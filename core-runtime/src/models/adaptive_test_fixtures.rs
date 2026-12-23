//! Shared adaptive-policy fixtures (tests only). Every tier, digest and
//! evidence record is synthetic planner input, not a qualification.

use std::sync::Arc;

use serde_json::{json, Value};

use super::adaptive_policy::AdaptiveSelectionPolicy;
use super::backend_capabilities::{
    BackendKind, ExecutionTarget, InferenceTask, RuntimeBackendCapabilities, ServingPath,
    CAPABILITY_SCHEMA_VERSION,
};
use super::evidence_test_fixtures::fill;
use super::hardware_profile::HardwareProfile;
use super::lifecycle::ArtifactSetBinding;
use super::selection_evidence::{EvidenceKey, EvidenceRecord};

pub(crate) fn tier(id: &str, digest: char) -> Value {
    json!({ "id": id, "path": format!("models/{id}.gguf"), "sha256": fill(digest) })
}

/// An enabled policy over `tiers` (lowest first) with zero dwell/cooldown.
pub(crate) fn policy_value(tiers: Vec<Value>) -> Value {
    json!({
        "schema_version": 1,
        "enabled": true,
        "task": "text_generation",
        "tiers": tiers,
        "dwell_ms": 0,
        "cooldown_ms": 0,
        "window_ms": 600000,
        "max_switches_per_window": 10,
        "min_improvement_bps": 1000,
        "quality_floor_bps": 0,
        "pressure_queue_depth": 4,
        "idle_queue_depth": 0,
        "release_wait_ms": 2000,
        "evaluate_every_ms": 100,
        "evidence_catalog": { "path": "catalog.json", "sha256": fill('8') },
        "workload": { "path": "workload.json", "sha256": fill('9') }
    })
}

/// Add a host RAM gate: margin 100 B, low 50 B, both holds 5000 ms.
pub(crate) fn with_host_memory(mut value: Value) -> Value {
    value["host_memory"] = json!({
        "margin_bytes": 100, "low_bytes": 50, "low_hold_ms": 5000, "room_hold_ms": 5000
    });
    value
}

/// Add a VRAM gate measured at 99 layers (margin 10 B, hold 5000 ms); tier
/// `i` is given `(i + 1) * 100` measured bytes.
pub(crate) fn with_vram(mut value: Value) -> Value {
    value["vram"] = json!({
        "margin_bytes": 10, "measured_gpu_layers": 99, "room_hold_ms": 5000
    });
    let tiers = value["tiers"].as_array_mut().expect("tiers");
    for (index, tier) in tiers.iter_mut().enumerate() {
        tier["vram_bytes"] = json!((index + 1) * 100);
    }
    value
}

pub(crate) fn policy(value: &Value) -> AdaptiveSelectionPolicy {
    AdaptiveSelectionPolicy::from_json(&serde_json::to_vec(value).unwrap()).expect("valid policy")
}

/// Low (`1`), mid (`2`) and high (`3`) tiers.
pub(crate) fn three_tiers() -> Vec<Value> {
    vec![tier("low", '1'), tier("mid", '2'), tier("high", '3')]
}

pub(crate) fn record(quality_bps: u16, p95_inference_ms: u64) -> EvidenceRecord {
    EvidenceRecord {
        key: EvidenceKey {
            artifact_set_sha256: fill('a'),
            runtime_sha256: fill('b'),
            environment_sha256: fill('c'),
            workload_sha256: fill('d'),
            backend: BackendKind::Gguf,
            task: InferenceTask::TextGeneration,
            target: ExecutionTarget::Cpu,
        },
        receipt_sha256: fill('e'),
        quality_bps,
        p95_inference_ms,
        p95_cold_load_ms: Some(50),
        resident_memory_bytes: 100,
        working_memory_bytes: 10,
        streaming_supported: true,
    }
}

pub(crate) fn gguf_catalog() -> Vec<RuntimeBackendCapabilities> {
    vec![RuntimeBackendCapabilities {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        backend: BackendKind::Gguf,
        model_formats: vec!["gguf".into()],
        compiled_paths: vec![ServingPath::new(
            InferenceTask::TextGeneration,
            ExecutionTarget::Cpu,
        )],
        supports_streaming: true,
        supports_kv_cache: true,
        qualified_paths: Vec::new(),
    }]
}

/// A valid local profile with `free` bytes of admission headroom.
pub(crate) fn hardware(free: Option<u64>) -> HardwareProfile {
    let mut profile = HardwareProfile::detect_local();
    profile.unreserved_ram_bytes = free;
    profile
}

pub(crate) fn binding(digest: char) -> ArtifactSetBinding {
    ArtifactSetBinding {
        sha256: fill(digest),
        manifest: Arc::from(&b"{}"[..]),
    }
}

#[path = "adaptive_memory_test_fixtures.rs"]
pub(crate) mod memory;
