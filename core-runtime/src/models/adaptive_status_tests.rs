//! Adaptive status recording (model-free; a local cell, never the daemon's).

use std::time::{Duration, Instant};

use super::*;
use crate::models::transition::SwitchRefusal;

fn configured(cooldown_ms: u64) -> AdaptiveStatusCell {
    let cell = AdaptiveStatusCell::new();
    let tiers = vec!["small".to_string(), "large".to_string()];
    cell.configure(true, tiers, Duration::from_millis(cooldown_ms));
    cell
}

#[test]
fn unconfigured_or_cleared_status_reads_disabled_without_tiers() {
    let cell = AdaptiveStatusCell::new();
    assert_eq!(
        cell.snapshot(Instant::now()),
        AdaptiveStatusSnapshot::default()
    );
    let cell = configured(0);
    cell.clear();
    let status = cell.snapshot(Instant::now());
    assert!(!status.enabled && status.tiers.is_empty());
}

#[test]
fn a_hold_records_its_reason_and_the_resident_tier() {
    let cell = configured(1_000);
    let now = Instant::now();
    cell.record_step(&StepOutcome::Held(Hold::Steady), Some("small".into()), now);
    let status = cell.snapshot(now);
    assert!(status.enabled);
    assert_eq!(status.tiers, vec!["small", "large"]);
    assert_eq!(status.current_tier.as_deref(), Some("small"));
    assert_eq!(status.last_decision.as_deref(), Some("steady"));
    assert!(status.last_switch.is_none());
    assert_eq!(status.cooldown_remaining_ms, 0, "no attempt yet");
    let planner = StepOutcome::Held(Hold::Planner("detail is not kept".into()));
    cell.record_step(&planner, None, now);
    let status = cell.snapshot(now);
    assert_eq!(status.last_decision.as_deref(), Some("planner"));
    assert_eq!(status.current_tier, None);
}

#[test]
fn an_attempt_records_outcome_time_and_cooldown() {
    let cell = configured(1_000);
    let at = Instant::now();
    let step = StepOutcome::Attempted {
        to_tier: 1,
        outcome: SwitchOutcome::Refused(SwitchRefusal::Busy),
    };
    cell.record_step(&step, Some("small".into()), at);
    let status = cell.snapshot(at + Duration::from_millis(400));
    assert_eq!(status.last_decision.as_deref(), Some("switch_attempted"));
    let last = status.last_switch.expect("last switch");
    assert_eq!(last.to_tier, "large");
    assert_eq!(last.outcome, "refused");
    assert!(last.at_unix_ms > 0);
    assert_eq!(status.cooldown_remaining_ms, 600);
    let later = cell.snapshot(at + Duration::from_secs(5));
    assert_eq!(later.cooldown_remaining_ms, 0);
}

#[test]
fn switch_outcomes_use_the_switch_phase_vocabulary() {
    let rolled = SwitchOutcome::RolledBack {
        cause: "c".into(),
        restored_handle: 3,
    };
    assert_eq!(outcome_name(&rolled), "rolled_back_unverified");
    let unknown = SwitchOutcome::Unknown { reason: "r".into() };
    assert_eq!(outcome_name(&unknown), "unknown");
    assert_eq!(hold_reason(&Hold::Cooldown), "cooldown");
    assert_eq!(hold_reason(&Hold::TransitionCost), "transition_cost");
    assert_eq!(hold_reason(&Hold::NoResidentTier), "no_resident_tier");
}
