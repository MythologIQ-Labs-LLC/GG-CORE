//! `last_switch_cause` on the authenticated status (#137 R3): the closed
//! code only, read with the attempt, absent otherwise, legacy-compatible.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use super::*;
use crate::ipc::protocol_adaptive_types::AdaptiveSwitchCause;
use crate::models::adaptive_executor::StepOutcome;
use crate::models::load_cause::LoadCause;
use crate::models::transition::SwitchOutcome;

const SECRET_TEXT: &str = "D:/models/high.gguf sha256 6a1a2eb6 hashes to 0badc0de";

fn rolled_back(kind: Option<LoadCause>) -> Value {
    let cell = AdaptiveStatusCell::new();
    cell.configure(true, vec!["low".into(), "high".into()], Duration::ZERO);
    let outcome = SwitchOutcome::RolledBack {
        cause: SECRET_TEXT.into(),
        restored_handle: 9,
        kind,
    };
    let step = StepOutcome::Attempted {
        to_tier: 1,
        outcome,
        trigger: crate::models::adaptive_runtime::status::SwitchTrigger::QueueIdle,
    };
    cell.record_step(&step, Some("low".into()), Instant::now());
    serde_json::to_value(adaptive_status_response(&cell, Instant::now())).unwrap()
}

#[test]
fn a_target_digest_mismatch_reads_as_the_closed_code_only() {
    let wire = rolled_back(Some(LoadCause::DigestMismatch));
    assert_eq!(
        wire["last_switch"]["outcome"],
        json!("rolled_back_unverified")
    );
    assert_eq!(wire["last_switch_cause"], json!("target_hash_mismatch"));
    let text = wire.to_string();
    for leak in ["models", "gguf", "6a1a2eb6", "0badc0de", "hashes to", "D:"] {
        assert!(!text.contains(leak), "{leak} leaked: {text}");
    }
}

#[test]
fn an_unattributed_rollback_reads_unknown() {
    let wire = rolled_back(None);
    assert_eq!(wire["last_switch_cause"], json!("unknown"));
}

#[test]
fn without_a_rollback_the_key_is_absent_and_the_old_conversion_omits_it() {
    let cell = AdaptiveStatusCell::new();
    cell.configure(true, vec!["low".into()], Duration::ZERO);
    let wire = serde_json::to_value(adaptive_status_response(&cell, Instant::now())).unwrap();
    assert!(wire.get("last_switch_cause").is_none(), "{wire}");
    let old: AdaptiveStatusResponse = cell.snapshot(Instant::now()).into();
    assert_eq!(old.last_switch_cause, None);
}

/// The pre-#137 response shape, as an older client deserialises it.
#[derive(Deserialize)]
struct LegacyResponse {
    enabled: bool,
    last_switch: Option<Value>,
}

#[test]
fn legacy_json_reads_in_both_directions() {
    let legacy: AdaptiveStatusResponse =
        serde_json::from_value(json!({ "enabled": true, "tiers": ["low"] })).unwrap();
    assert_eq!(legacy.last_switch_cause, None);
    let old: LegacyResponse =
        serde_json::from_value(rolled_back(Some(LoadCause::DigestMismatch))).unwrap();
    assert!(old.enabled && old.last_switch.is_some());
    let future: AdaptiveStatusResponse = serde_json::from_value(json!({
        "enabled": true, "last_switch_cause": "a_code_from_a_newer_daemon"
    }))
    .unwrap();
    assert_eq!(future.last_switch_cause, Some(AdaptiveSwitchCause::Unknown));
}
