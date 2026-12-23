//! Additive memory fields on `adaptive_status_response` (#137): present
//! only when known, the trigger round-trips, older shapes still parse.

use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::ipc::protocol_adaptive_types::AdaptiveSwitchTrigger;
use crate::models::adaptive_controller::Hold;
use crate::models::adaptive_executor::{MemoryReport, StepOutcome};
use crate::models::adaptive_runtime::status::SwitchTrigger;
use crate::models::load_cause::LoadCause;
use crate::models::transition::SwitchOutcome;

fn configured() -> AdaptiveStatusCell {
    let cell = AdaptiveStatusCell::new();
    cell.configure(true, vec!["low".into(), "high".into()], Duration::ZERO);
    cell
}

fn wire(cell: &AdaptiveStatusCell) -> Value {
    serde_json::to_value(adaptive_status_response(cell, Instant::now())).unwrap()
}

fn attempt(trigger: SwitchTrigger) -> StepOutcome {
    let outcome = SwitchOutcome::RolledBack {
        cause: "never exposed".into(),
        restored_handle: 9,
        kind: Some(LoadCause::DigestMismatch),
    };
    StepOutcome::Attempted {
        to_tier: 0,
        outcome,
        trigger,
    }
}

#[test]
fn absent_memory_values_are_omitted_not_null() {
    let cell = configured();
    let held = StepOutcome::Held(Hold::Steady);
    cell.record_step(&held, Some("low".into()), Instant::now());
    let body = wire(&cell);
    for key in [
        "host_available_bytes",
        "device_free_bytes",
        "memory_low_ms",
        "last_switch_trigger",
    ] {
        assert!(body.get(key).is_none(), "{key} must be omitted: {body}");
    }
}

#[test]
fn readings_and_memory_hold_codes_reach_the_wire() {
    let cell = configured();
    let report = MemoryReport {
        host_available_bytes: Some(11 << 30),
        device_free_bytes: Some(925 << 20),
        memory_low_ms: Some(2_500),
    };
    let held = StepOutcome::Held(Hold::MemorySettling);
    cell.record_step_with(&held, Some("low".into()), Instant::now(), report);
    let body = wire(&cell);
    assert_eq!(body["host_available_bytes"], json!(11u64 << 30));
    assert_eq!(body["device_free_bytes"], json!(925u64 << 20));
    assert_eq!(body["memory_low_ms"], json!(2_500));
    assert_eq!(body["last_decision"], json!("memory_settling"));
}

#[test]
fn the_trigger_round_trips_and_the_cause_is_unchanged() {
    for (trigger, code, parsed) in [
        (
            SwitchTrigger::QueueIdle,
            "queue_idle",
            AdaptiveSwitchTrigger::QueueIdle,
        ),
        (
            SwitchTrigger::QueuePressure,
            "queue_pressure",
            AdaptiveSwitchTrigger::QueuePressure,
        ),
        (
            SwitchTrigger::HostMemoryLow,
            "host_memory_low",
            AdaptiveSwitchTrigger::HostMemoryLow,
        ),
    ] {
        let cell = configured();
        cell.record_step(&attempt(trigger), Some("high".into()), Instant::now());
        let body = wire(&cell);
        assert_eq!(body["last_switch_trigger"], json!(code));
        assert_eq!(body["last_switch_cause"], json!("target_hash_mismatch"));
        assert!(body["last_switch"].get("trigger").is_none());
        let back: AdaptiveStatusResponse = serde_json::from_value(body).unwrap();
        assert_eq!(back.last_switch_trigger, Some(parsed));
        assert_eq!(parsed.as_str(), code);
    }
}

#[test]
fn old_and_future_shapes_still_parse() {
    let old: AdaptiveStatusResponse = serde_json::from_value(json!({
        "enabled": true, "tiers": ["low"], "cooldown_remaining_ms": 0,
        "last_switch": { "to_tier": "low", "outcome": "refused", "at_unix_ms": 1 }
    }))
    .unwrap();
    assert_eq!(old.last_switch_trigger, None);
    assert_eq!(old.host_available_bytes, None);
    assert_eq!(old.device_free_bytes, None);
    assert_eq!(old.memory_low_ms, None);
    let future: AdaptiveStatusResponse = serde_json::from_value(json!({
        "enabled": true, "last_switch_trigger": "a_trigger_from_a_newer_daemon"
    }))
    .unwrap();
    assert_eq!(
        future.last_switch_trigger,
        Some(AdaptiveSwitchTrigger::Unknown)
    );
}
