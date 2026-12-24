//! Optional memory fields of the adaptive policy (model-free): a legacy file
//! is unchanged, each new field is accepted, and unsafe shapes are refused.

use serde_json::{json, Value};

use crate::models::adaptive_policy::{AdaptivePolicyError, AdaptiveSelectionPolicy};
use crate::models::adaptive_test_fixtures::{
    policy_value, three_tiers, with_host_memory, with_vram,
};

fn parse(value: &Value) -> Result<AdaptiveSelectionPolicy, AdaptivePolicyError> {
    AdaptiveSelectionPolicy::from_json(&serde_json::to_vec(value).unwrap())
}

fn refused(value: &Value, case: &str) {
    assert!(
        matches!(parse(value), Err(AdaptivePolicyError::Invalid(_))),
        "{case} must be refused as invalid"
    );
}

fn gated() -> Value {
    with_vram(with_host_memory(policy_value(three_tiers())))
}

#[test]
fn a_legacy_file_parses_unchanged_and_takes_no_memory_path() {
    let policy = parse(&policy_value(three_tiers())).expect("legacy policy");
    assert_eq!(policy.host_memory, None);
    assert_eq!(policy.vram, None);
    assert!(policy.tiers.iter().all(|tier| tier.vram_bytes.is_none()));
    assert!(!policy.memory_gated());
    assert_eq!(policy.room_hold(None), std::time::Duration::ZERO);
    assert_eq!(policy.schema_version, 1);
}

#[test]
fn each_new_field_is_accepted_and_read() {
    let policy = parse(&gated()).expect("gated policy");
    let host = policy.host_memory.as_ref().expect("host_memory");
    assert_eq!((host.margin_bytes, host.low_bytes), (100, 50));
    assert_eq!((host.low_hold_ms, host.room_hold_ms), (5_000, 5_000));
    let vram = policy.vram.as_ref().expect("vram");
    assert_eq!((vram.margin_bytes, vram.measured_gpu_layers), (10, 99));
    let measured: Vec<_> = policy.tiers.iter().map(|tier| tier.vram_bytes).collect();
    assert_eq!(measured, vec![Some(100), Some(200), Some(300)]);
    assert!(policy.memory_gated());
    let mut longer = gated();
    longer["vram"]["room_hold_ms"] = json!(9_000);
    let policy = parse(&longer).expect("valid");
    let hold = |layers| policy.room_hold(layers).as_millis();
    assert_eq!((hold(Some(99)), hold(None)), (9_000, 9_000), "the longer");
    assert_eq!(hold(Some(0)), 5_000, "zero layers: the vram hold is off");
    assert!(policy.vram_applies(None) && !policy.vram_applies(Some(0)));
    assert!(parse(&with_host_memory(policy_value(three_tiers())))
        .expect("host only")
        .memory_gated());
    let vram_only = parse(&with_vram(policy_value(three_tiers()))).expect("vram only");
    assert!(vram_only.memory_gated() && vram_only.gates_apply(Some(99)));
    assert!(
        !vram_only.gates_apply(Some(0)),
        "no gate applies at zero layers"
    );
    assert_eq!(vram_only.room_hold(Some(0)), std::time::Duration::ZERO);
}

#[test]
fn low_must_be_below_margin_and_bytes_nonzero() {
    for (low, margin, case) in [
        (100, 100, "low == margin"),
        (101, 100, "low > margin"),
        (0, 100, "zero low"),
        (0, 0, "zero margin"),
    ] {
        let mut value = gated();
        value["host_memory"]["low_bytes"] = json!(low);
        value["host_memory"]["margin_bytes"] = json!(margin);
        refused(&value, case);
    }
    let mut value = gated();
    value["vram"]["margin_bytes"] = json!(0);
    refused(&value, "zero vram margin");
}

#[test]
fn hold_times_below_the_floor_or_the_tick_are_refused() {
    for (block, field) in [
        ("host_memory", "low_hold_ms"),
        ("host_memory", "room_hold_ms"),
        ("vram", "room_hold_ms"),
    ] {
        for bad in [0, 4_999] {
            let mut value = gated();
            value[block][field] = json!(bad);
            refused(&value, field);
        }
        let mut slow_tick = gated();
        slow_tick["evaluate_every_ms"] = json!(6_000);
        refused(&slow_tick, "hold below evaluate_every_ms");
        let mut at_tick = gated();
        at_tick["evaluate_every_ms"] = json!(5_000);
        assert!(parse(&at_tick).is_ok(), "hold == tick is accepted");
    }
}

#[test]
fn vram_bytes_must_be_on_every_tier_and_only_with_a_vram_block() {
    let mut some_only = gated();
    some_only["tiers"][1]
        .as_object_mut()
        .unwrap()
        .remove("vram_bytes");
    refused(&some_only, "vram_bytes on some tiers only");
    let mut zero = gated();
    zero["tiers"][2]["vram_bytes"] = json!(0);
    refused(&zero, "zero vram_bytes");
    let mut orphan = with_host_memory(policy_value(three_tiers()));
    orphan["tiers"][0]["vram_bytes"] = json!(100);
    refused(&orphan, "vram_bytes without a vram block");
    let mut cpu_measured = gated();
    cpu_measured["vram"]["measured_gpu_layers"] = json!(0);
    refused(&cpu_measured, "measured_gpu_layers == 0");
}

#[test]
fn host_memory_needs_two_window_slots_and_a_window_covering_the_hold() {
    let mut one_slot = gated();
    one_slot["max_switches_per_window"] = json!(1);
    refused(&one_slot, "host_memory with one switch per window");
    let mut legacy_one_slot = policy_value(three_tiers());
    legacy_one_slot["max_switches_per_window"] = json!(1);
    assert!(parse(&legacy_one_slot).is_ok(), "legacy keeps one slot");
    for block in ["host_memory", "vram"] {
        let mut short_window = gated();
        short_window["window_ms"] = json!(5_000);
        short_window[block]["room_hold_ms"] = json!(5_001);
        refused(&short_window, "window_ms below room_hold_ms");
    }
    let mut equal = gated();
    equal["window_ms"] = json!(5_000);
    assert!(
        parse(&equal).is_ok(),
        "window_ms == room_hold_ms is accepted"
    );
}

#[test]
fn unknown_memory_fields_are_refused_as_invalid_json() {
    for block in ["host_memory", "vram"] {
        let mut value = gated();
        value[block]["surprise"] = json!(1);
        assert!(matches!(
            parse(&value),
            Err(AdaptivePolicyError::InvalidJson)
        ));
    }
}
