//! Live pressure is not benchmark qualification; all candidate checks remain.
use super::*;
use crate::models::adaptive_test_fixtures::{
    gguf_catalog, hardware, policy, policy_value, record, three_tiers,
};
use serde_json::json;

fn evaluate(
    age: u64,
    depth: usize,
    other: usize,
    active: usize,
    ceiling: Option<u64>,
    streaming: bool,
) -> Decision {
    let mut value = policy_value(three_tiers());
    value["pressure_queue_wait_ms"] = json!(100);
    value["max_candidate_p95_ms"] = json!(ceiling);
    let policy = policy(&value);
    let now = Instant::now();
    let state = AdaptiveState::new(now);
    let mut low = record(6000, 100);
    low.streaming_supported = false;
    let mid = record(7500, 200);
    let high = record(9000, 400);
    let evidence = [Some(&low), Some(&mid), Some(&high)];
    let facts = PlanningFacts {
        evidence: &evidence,
        hardware: &hardware(Some(1000)),
        compiled: &gguf_catalog(),
        budget_bytes: 1000,
        require_streaming: streaming,
    };
    let resident = ResidentView {
        model_id: "mid",
        handle: ModelHandle::new(7),
        custody_verified: true,
    };
    decide_explained(
        &policy,
        &state,
        AdaptiveSignals {
            now,
            queue_depth: depth,
            oldest_wait_ms: age,
            other_pending: other,
            active_work: active,
            memory: MemoryInputs::default(),
        },
        resident,
        &facts,
    )
}

#[test]
fn oldest_matching_wait_can_downshift_below_depth_threshold() {
    assert!(matches!(
        evaluate(99, 1, 0, 0, None, false),
        Decision::Hold(Hold::Steady)
    ));
    assert!(matches!(
        evaluate(100, 1, 0, 0, None, false),
        Decision::Switch { to_tier: 0, .. }
    ));
}

#[test]
fn unrelated_or_active_work_prevents_idle_escalation() {
    for (other, active) in [(1, 0), (0, 1)] {
        assert!(matches!(
            evaluate(0, 0, other, active, None, false),
            Decision::Hold(Hold::BusyOtherWork)
        ));
    }
    assert!(matches!(
        evaluate(0, 0, 0, 0, None, false),
        Decision::Switch { to_tier: 2, .. }
    ));
}

#[test]
fn candidate_latency_ceiling_and_streaming_are_hard_gates() {
    assert!(matches!(
        evaluate(0, 0, 0, 0, Some(399), false),
        Decision::Hold(Hold::CandidateLatency)
    ));
    assert!(matches!(
        evaluate(0, 0, 0, 0, Some(400), false),
        Decision::Switch { to_tier: 2, .. }
    ));
    assert!(matches!(
        evaluate(100, 1, 0, 0, Some(99), false),
        Decision::Hold(Hold::CandidateLatency)
    ));
    assert!(matches!(
        evaluate(100, 1, 0, 0, None, true),
        Decision::Hold(Hold::Planner(_))
    ));
}

#[test]
fn invalid_limits_and_attempt_budgets_refuse() {
    for (field, bad) in [
        ("pressure_queue_wait_ms", 0),
        ("max_candidate_p95_ms", 0),
        ("max_switches_per_window", 257),
    ] {
        let mut value = policy_value(three_tiers());
        value[field] = json!(bad);
        assert!(AdaptiveSelectionPolicy::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
}

#[test]
fn deferred_pressure_is_instance_bound_expires_and_clears_on_attempt() {
    use std::time::Duration;
    let now = Instant::now();
    let window = Duration::from_millis(100);
    let mut state = AdaptiveState::new(now);
    let handle = ModelHandle::new(7);
    state.defer_downshift(handle, now, window);
    assert!(state.deferred_for(handle, now + Duration::from_millis(99), window));
    assert!(!state.deferred_for(ModelHandle::new(8), now, window));
    state.defer_downshift(handle, now + Duration::from_millis(50), window);
    assert!(!state.deferred_for(handle, now + window, window));
    state.defer_downshift(handle, now + window, window);
    assert!(state.deferred_for(handle, now + window, window));
    state.record_attempt(now + window);
    assert!(!state.deferred_for(handle, now + window, window));
}

#[test]
fn deferred_pressure_replans_downward_at_idle() {
    let policy = policy(&policy_value(three_tiers()));
    let signals = AdaptiveSignals {
        now: Instant::now(),
        queue_depth: 0,
        oldest_wait_ms: 0,
        other_pending: 0,
        active_work: 0,
        memory: MemoryInputs::default(),
    };
    assert_eq!(direction(&policy, signals, 1, false), Ok(2));
    assert_eq!(direction(&policy, signals, 1, true), Ok(0));
}
