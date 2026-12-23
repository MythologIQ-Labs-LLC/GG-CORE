//! Memory fields of the adaptive status (model-free; a local cell): hold
//! codes, the switch trigger and the last readings.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::*;

fn configured() -> AdaptiveStatusCell {
    let cell = AdaptiveStatusCell::new();
    let tiers = vec!["low".to_string(), "high".to_string()];
    cell.configure(true, tiers, Duration::ZERO);
    cell
}

fn rolled_back(trigger: SwitchTrigger) -> StepOutcome {
    let outcome = SwitchOutcome::RolledBack {
        cause: "never exposed".into(),
        restored_handle: 7,
        kind: Some(LoadCause::DigestMismatch),
    };
    StepOutcome::Attempted {
        to_tier: 1,
        outcome,
        trigger,
    }
}

#[test]
fn every_hold_code_is_distinct_and_the_memory_codes_are_the_documented_ones() {
    let memory = [
        (Hold::HostMemory, "host_memory"),
        (Hold::HostMemoryUnknown, "host_memory_unknown"),
        (Hold::DeviceMemory, "device_memory"),
        (Hold::DeviceMemoryUnknown, "device_memory_unknown"),
        (Hold::MemorySettling, "memory_settling"),
        (Hold::MemoryBackoff, "memory_backoff"),
        (Hold::NoMemoryGain, "no_memory_gain"),
    ];
    for (hold, code) in &memory {
        assert_eq!(hold_reason(hold), *code);
    }
    let earlier = [
        Hold::Disabled,
        Hold::NoResidentTier,
        Hold::AmbiguousResident,
        Hold::UnverifiedCustody,
        Hold::Dwell,
        Hold::Cooldown,
        Hold::WindowBudget,
        Hold::Steady,
        Hold::AtTopTier,
        Hold::AtBottomTier,
        Hold::MissingEvidence,
        Hold::NoQualityGain,
        Hold::BelowImprovement,
        Hold::BusyOtherWork,
        Hold::CandidateLatency,
        Hold::PendingPinnedWork,
        Hold::Planner(String::new()),
    ];
    let all = earlier.iter().chain(memory.iter().map(|(hold, _)| hold));
    let codes: HashSet<&str> = all.map(hold_reason).collect();
    assert_eq!(codes.len(), earlier.len() + memory.len());
    assert!(!codes.contains("switch_attempted"));
}

#[test]
fn the_trigger_is_recorded_with_the_attempt_and_the_cause_is_unchanged() {
    for trigger in [
        SwitchTrigger::QueueIdle,
        SwitchTrigger::QueuePressure,
        SwitchTrigger::HostMemoryLow,
    ] {
        let cell = configured();
        let now = Instant::now();
        cell.record_step(&rolled_back(trigger), Some("low".into()), now);
        let (status, cause) = cell.snapshot_with_cause(now);
        let last = status.last_switch.expect("last switch");
        assert_eq!(last.trigger, trigger);
        assert_eq!(last.outcome, "rolled_back_unverified");
        assert_eq!(cause, Some(LastSwitchCause::TargetHashMismatch));
    }
}

#[test]
fn a_hold_keeps_the_last_switch_and_its_trigger() {
    let cell = configured();
    let now = Instant::now();
    let step = rolled_back(SwitchTrigger::HostMemoryLow);
    cell.record_step(&step, Some("low".into()), now);
    cell.record_step(&StepOutcome::Held(Hold::MemoryBackoff), None, now);
    let status = cell.snapshot(now);
    assert_eq!(status.last_decision.as_deref(), Some("memory_backoff"));
    let last = status.last_switch.expect("kept");
    assert_eq!(last.trigger, SwitchTrigger::HostMemoryLow);
}

#[test]
fn each_evaluation_replaces_the_memory_readings() {
    let cell = configured();
    let now = Instant::now();
    let held = StepOutcome::Held(Hold::HostMemory);
    let report = MemoryReport {
        host_available_bytes: Some(4_096),
        device_free_bytes: Some(512),
        memory_low_ms: Some(1_500),
    };
    cell.record_step_with(&held, Some("low".into()), now, report);
    let status = cell.snapshot(now);
    assert_eq!(status.host_available_bytes, Some(4_096));
    assert_eq!(status.device_free_bytes, Some(512));
    assert_eq!(status.memory_low_ms, Some(1_500));
    cell.record_step_with(&held, None, now, MemoryReport::default());
    let status = cell.snapshot(now);
    assert_eq!(status.host_available_bytes, None);
    assert_eq!(status.device_free_bytes, None);
    assert_eq!(status.memory_low_ms, None);
}
