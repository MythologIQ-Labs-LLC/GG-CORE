//! Strict adaptive policy parsing and pinned loading (model-free).

use serde_json::{json, Value};

use super::*;
use crate::models::adaptive_test_fixtures::{policy_value, three_tiers, tier};
use crate::models::evidence_test_fixtures::{digest_of, fill};
use crate::models::ModelLoader;

fn parse(value: &Value) -> Result<AdaptiveSelectionPolicy, AdaptivePolicyError> {
    AdaptiveSelectionPolicy::from_json(&serde_json::to_vec(value).unwrap())
}

fn refused(value: &Value, case: &str) {
    assert!(parse(value).is_err(), "{case} must be refused");
}

#[test]
fn valid_policy_parses_with_custody_required_by_default() {
    let policy = parse(&policy_value(three_tiers())).expect("valid");
    assert!(policy.enabled);
    assert!(policy.require_custody);
    assert_eq!(policy.tiers.len(), 3);
    assert_eq!(
        policy.release_wait(),
        std::time::Duration::from_millis(2000)
    );
}

#[test]
fn enabled_defaults_to_false() {
    let mut value = policy_value(three_tiers());
    value.as_object_mut().unwrap().remove("enabled");
    assert!(!parse(&value).expect("valid").enabled);
}

#[test]
fn unknown_fields_and_schema_are_refused() {
    let mut extra = policy_value(three_tiers());
    extra["surprise"] = json!(1);
    assert!(matches!(
        parse(&extra),
        Err(AdaptivePolicyError::InvalidJson)
    ));
    let mut tier_extra = policy_value(three_tiers());
    tier_extra["tiers"][0]["weight"] = json!(1);
    assert!(matches!(
        parse(&tier_extra),
        Err(AdaptivePolicyError::InvalidJson)
    ));
    let mut schema = policy_value(three_tiers());
    schema["schema_version"] = json!(2);
    refused(&schema, "schema 2");
}

#[test]
fn invalid_tiers_are_refused() {
    refused(&policy_value(vec![tier("only", '1')]), "one tier");
    refused(
        &policy_value(vec![tier("a", '1'), tier("a", '2')]),
        "duplicate id",
    );
    let mut path = policy_value(three_tiers());
    path["tiers"][1]["path"] = json!("models/mid.onnx");
    refused(&path, "non-GGUF path");
    let mut outside = policy_value(three_tiers());
    outside["tiers"][1]["path"] = json!("tokenizers/mid.gguf");
    refused(&outside, "outside models/");
    let mut digest = policy_value(three_tiers());
    digest["tiers"][2]["sha256"] = json!(fill('A'));
    refused(&digest, "uppercase digest");
    let mut id = policy_value(three_tiers());
    id["tiers"][0]["id"] = json!("low tier");
    refused(&id, "id with a space");
}

#[test]
fn out_of_range_limits_are_refused() {
    let cases: [(&str, Value); 8] = [
        ("idle_queue_depth", json!(4)),
        ("release_wait_ms", json!(0)),
        ("release_wait_ms", json!(120_001)),
        ("evaluate_every_ms", json!(50)),
        ("window_ms", json!(0)),
        ("max_switches_per_window", json!(0)),
        ("min_improvement_bps", json!(10_001)),
        ("require_custody", json!(false)),
    ];
    for (field, bad) in cases {
        let mut value = policy_value(three_tiers());
        value[field] = bad;
        refused(&value, field);
    }
    let mut task = policy_value(three_tiers());
    task["task"] = json!("embedding");
    refused(&task, "embedding task");
    let mut pin = policy_value(three_tiers());
    pin["workload"]["sha256"] = json!("abc");
    refused(&pin, "short workload pin");
}

#[test]
fn oversized_policy_is_refused_before_parsing() {
    let bytes = vec![b' '; MAX_POLICY_BYTES + 1];
    assert!(matches!(
        AdaptiveSelectionPolicy::from_json(&bytes),
        Err(AdaptivePolicyError::TooLarge)
    ));
}

const WEIGHTS: &[u8] = b"tier weights";

/// A staged base with two tier files, one inventory, catalog and workload.
fn staged() -> (tempfile::TempDir, Value) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/low.gguf"), WEIGHTS).unwrap();
    std::fs::write(dir.path().join("models/high.gguf"), b"high weights").unwrap();
    let inventory = serde_json::to_vec(&json!({ "schema_version": 1, "assets": [
        { "role": "weights", "path": "models/low.gguf", "size_bytes": WEIGHTS.len(), "sha256": digest_of(WEIGHTS) }
    ]}))
    .unwrap();
    std::fs::write(dir.path().join("low.inventory.json"), &inventory).unwrap();
    let workload = crate::models::evidence_test_fixtures::text_workload_bytes();
    std::fs::write(dir.path().join("workload.json"), &workload).unwrap();
    let catalog = crate::models::evidence_test_fixtures::catalog_bytes_for(&workload);
    std::fs::write(dir.path().join("catalog.json"), &catalog).unwrap();
    let mut value = policy_value(vec![tier("low", '1'), tier("high", '2')]);
    let at = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    value["tiers"][0]["sha256"] = json!(digest_of(WEIGHTS));
    value["tiers"][0]["artifact_manifest"] =
        json!({ "path": at("low.inventory.json"), "sha256": digest_of(&inventory) });
    value["evidence_catalog"] =
        json!({ "path": at("catalog.json"), "sha256": digest_of(&catalog) });
    value["workload"] = json!({ "path": at("workload.json"), "sha256": digest_of(&workload) });
    (dir, value)
}

fn load(
    dir: &tempfile::TempDir,
    value: &Value,
) -> Result<LoadedAdaptivePolicy, AdaptivePolicyError> {
    let path = dir.path().join("policy.json");
    std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    load_adaptive_policy(&path, &ModelLoader::new(dir.path().to_path_buf()))
}

#[test]
fn pinned_inputs_load_and_tier_inventory_binds_to_its_weights() {
    let (dir, value) = staged();
    let loaded = load(&dir, &value).expect("loads");
    assert_eq!(loaded.tier_sets.len(), 2);
    assert!(
        loaded.tier_sets[0].is_some(),
        "low is bound to its inventory"
    );
    assert!(loaded.tier_sets[1].is_none(), "high names no inventory");
}

#[test]
fn tampered_pins_or_mismatched_tiers_are_refused() {
    let (dir, value) = staged();
    let mut catalog = value.clone();
    catalog["evidence_catalog"]["sha256"] = json!(fill('7'));
    assert!(matches!(
        load(&dir, &catalog),
        Err(AdaptivePolicyError::Catalog(_))
    ));
    let mut tier_digest = value.clone();
    tier_digest["tiers"][0]["sha256"] = json!(fill('6'));
    assert!(matches!(
        load(&dir, &tier_digest),
        Err(AdaptivePolicyError::TierArtifactSet(0, _))
    ));
    let mut escaping = value;
    escaping["tiers"][1]["path"] = json!("models/../outside.gguf");
    assert!(matches!(
        load(&dir, &escaping),
        Err(AdaptivePolicyError::Invalid(_) | AdaptivePolicyError::TierPath(1))
    ));
}

#[test]
fn downshift_cost_horizon_is_optional_and_bounded() {
    let mut value = policy_value(three_tiers());
    assert_eq!(
        parse(&value).unwrap().downshift_cost_horizon_requests,
        None
    );
    for horizon in [1, 1024] {
        value["downshift_cost_horizon_requests"] = json!(horizon);
        assert_eq!(
            parse(&value).unwrap().downshift_cost_horizon_requests,
            Some(horizon)
        );
    }
    for horizon in [0, 1025] {
        value["downshift_cost_horizon_requests"] = json!(horizon);
        refused(&value, "invalid cost horizon");
    }
}
