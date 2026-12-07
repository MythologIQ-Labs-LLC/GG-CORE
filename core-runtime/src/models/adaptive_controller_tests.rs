//! Pure adaptive controller decisions (model-free, synthetic evidence).

use std::time::Duration;

use serde_json::json;

use super::*;
use crate::models::adaptive_test_fixtures::{
    gguf_catalog, hardware, policy, policy_value, record, three_tiers,
};
use crate::models::evidence_test_fixtures::fill;
use crate::models::transition::ReleasePolicy;

/// low (q 6000, p95 100), mid (q 7500, p95 200), high (q 9000, p95 400).
fn records() -> Vec<EvidenceRecord> {
    vec![record(6_000, 100), record(7_500, 200), record(9_000, 400)]
}

fn resident(id: &str) -> ResidentView<'_> {
    ResidentView {
        model_id: id,
        handle: ModelHandle::new(7),
        custody_verified: true,
    }
}

struct Case {
    policy: AdaptiveSelectionPolicy,
    records: Vec<EvidenceRecord>,
    hardware: HardwareProfile,
    compiled: Vec<RuntimeBackendCapabilities>,
    budget: u64,
}

impl Case {
    fn new() -> Self {
        Self {
            policy: policy(&policy_value(three_tiers())),
            records: records(),
            hardware: hardware(Some(1_000)),
            compiled: gguf_catalog(),
            budget: 1_000,
        }
    }

    fn decide_at(&self, state: &AdaptiveState, depth: usize, at: Instant, who: &str) -> Decision {
        let evidence: Vec<Option<&EvidenceRecord>> = self.records.iter().map(Some).collect();
        self.decide_with(&evidence, state, depth, at, resident(who))
    }

    fn decide_with(
        &self,
        evidence: &[Option<&EvidenceRecord>],
        state: &AdaptiveState,
        depth: usize,
        at: Instant,
        who: ResidentView<'_>,
    ) -> Decision {
        let facts = PlanningFacts {
            evidence,
            hardware: &self.hardware,
            compiled: &self.compiled,
            budget_bytes: self.budget,
            require_streaming: false,
        };
        let signals = AdaptiveSignals {
            now: at,
            queue_depth: depth,
            oldest_wait_ms: 0,
            other_pending: 0,
            active_work: 0,
        };
        decide_explained(&self.policy, state, signals, who, &facts)
    }

    fn decide(&self, depth: usize, who: &str) -> Decision {
        let now = Instant::now();
        self.decide_at(&AdaptiveState::new(now), depth, now, who)
    }
}

fn held(decision: Decision) -> Hold {
    match decision {
        Decision::Hold(hold) => hold,
        Decision::Switch { to_tier, .. } => panic!("unexpected switch to tier {to_tier}"),
    }
}

#[test]
fn idle_queue_steps_up_one_tier_with_a_pinned_drain_first_request() {
    let Decision::Switch { request, to_tier } = Case::new().decide(0, "low") else {
        panic!("expected a switch")
    };
    assert_eq!(to_tier, 1);
    assert_eq!(
        (request.from_id.as_str(), request.to_id.as_str()),
        ("low", "mid")
    );
    assert_eq!(request.to_path, "models/mid.gguf");
    assert_eq!(request.expected_handle, ModelHandle::new(7));
    assert_eq!(request.expected_to_sha256, Some(fill('2')));
    assert_eq!(request.policy, ReleasePolicy::DrainBeforeUnload);
    assert_eq!(request.release_wait, Duration::from_millis(2000));
}

#[test]
fn pressure_steps_down_one_tier_and_steady_load_holds() {
    let case = Case::new();
    let Decision::Switch { to_tier, .. } = case.decide(4, "mid") else {
        panic!("expected a step down")
    };
    assert_eq!(to_tier, 0);
    assert_eq!(held(case.decide(2, "mid")), Hold::Steady);
    assert_eq!(held(case.decide(0, "high")), Hold::AtTopTier);
    assert_eq!(held(case.decide(9, "low")), Hold::AtBottomTier);
}

#[test]
fn disabled_by_default_never_switches() {
    let mut value = policy_value(three_tiers());
    value.as_object_mut().unwrap().remove("enabled");
    let mut case = Case::new();
    case.policy = policy(&value);
    assert_eq!(held(case.decide(0, "low")), Hold::Disabled);
    assert_eq!(held(case.decide(9, "high")), Hold::Disabled);
}

#[test]
fn dwell_cooldown_and_window_budget_prevent_flapping() {
    let mut value = policy_value(three_tiers());
    value["dwell_ms"] = json!(1_000);
    value["cooldown_ms"] = json!(5_000);
    value["max_switches_per_window"] = json!(2);
    let mut case = Case::new();
    case.policy = policy(&value);
    let start = Instant::now();
    let mut state = AdaptiveState::new(start);
    assert_eq!(held(case.decide_at(&state, 0, start, "low")), Hold::Dwell);
    let after_dwell = start + Duration::from_millis(1_500);
    assert!(matches!(
        case.decide_at(&state, 0, after_dwell, "low"),
        Decision::Switch { .. }
    ));
    state.record_attempt(after_dwell);
    let soon = after_dwell + Duration::from_millis(2_000);
    assert_eq!(held(case.decide_at(&state, 9, soon, "mid")), Hold::Cooldown);
    let later = after_dwell + Duration::from_millis(6_000);
    state.record_attempt(later);
    let much_later = later + Duration::from_millis(6_000);
    assert_eq!(
        held(case.decide_at(&state, 9, much_later, "mid")),
        Hold::WindowBudget
    );
}

#[test]
fn unverified_custody_or_unknown_resident_holds() {
    let case = Case::new();
    let evidence: Vec<_> = case.records.iter().map(Some).collect();
    let now = Instant::now();
    let state = AdaptiveState::new(now);
    let mut embedded = resident("low");
    embedded.custody_verified = false;
    assert_eq!(
        held(case.decide_with(&evidence, &state, 0, now, embedded)),
        Hold::UnverifiedCustody
    );
    assert_eq!(held(case.decide(0, "stranger")), Hold::NoResidentTier);
}

#[test]
fn missing_evidence_or_no_gain_holds() {
    let case = Case::new();
    let now = Instant::now();
    let state = AdaptiveState::new(now);
    let r = &case.records;
    let no_target = [Some(&r[0]), None, Some(&r[2])];
    assert_eq!(
        held(case.decide_with(&no_target, &state, 0, now, resident("low"))),
        Hold::MissingEvidence
    );
    let no_current = [None, Some(&r[1]), Some(&r[2])];
    assert_eq!(
        held(case.decide_with(&no_current, &state, 0, now, resident("low"))),
        Hold::MissingEvidence
    );
    let mut flat = case.records.clone();
    flat[1].quality_bps = flat[0].quality_bps;
    let flat_ev: Vec<_> = flat.iter().map(Some).collect();
    assert_eq!(
        held(case.decide_with(&flat_ev, &state, 0, now, resident("low"))),
        Hold::NoQualityGain
    );
    let mut close = case.records.clone();
    close[0].p95_inference_ms = 190; // only 5% faster than mid's 200
    let close_ev: Vec<_> = close.iter().map(Some).collect();
    assert_eq!(
        held(case.decide_with(&close_ev, &state, 9, now, resident("mid"))),
        Hold::BelowImprovement
    );
}

#[test]
fn planner_refusals_hold_over_budget_or_unknown_headroom() {
    let mut tight = Case::new();
    tight.budget = 50;
    assert!(matches!(held(tight.decide(0, "low")), Hold::Planner(_)));
    let mut blind = Case::new();
    blind.hardware = hardware(None);
    assert!(matches!(held(blind.decide(0, "low")), Hold::Planner(_)));
    let mut uncompiled = Case::new();
    uncompiled.compiled = Vec::new();
    assert!(matches!(
        held(uncompiled.decide(0, "low")),
        Hold::Planner(_)
    ));
}

#[test]
fn decide_is_the_explained_decision_without_the_reason() {
    let case = Case::new();
    let now = Instant::now();
    let state = AdaptiveState::new(now);
    let evidence: Vec<_> = case.records.iter().map(Some).collect();
    let facts = PlanningFacts {
        evidence: &evidence,
        hardware: &case.hardware,
        compiled: &case.compiled,
        budget_bytes: case.budget,
        require_streaming: false,
    };
    let signals = |queue_depth| AdaptiveSignals {
        now,
        queue_depth,
        oldest_wait_ms: 0,
        other_pending: 0,
        active_work: 0,
    };
    let up = decide(&case.policy, &state, signals(0), resident("low"), &facts);
    assert_eq!(up.map(|r| r.to_id), Some("mid".to_string()));
    assert!(decide(&case.policy, &state, signals(2), resident("low"), &facts).is_none());
}

// A controller that has been alive for hours must not treat a freshly
// operator-loaded model as if it had already satisfied its dwell period.
#[test]
fn exact_resident_change_restarts_dwell_without_resetting_attempt_budget() {
    let mut case = Case::new();
    case.policy.dwell_ms = 1_000;
    case.policy.cooldown_ms = 5_000;
    case.policy.max_switches_per_window = 1;
    let start = Instant::now();
    let mut state = AdaptiveState::new(start);
    let at = start + Duration::from_secs(60);
    let handle = ModelHandle::new(7);
    state.observe_resident(Some(handle), at);
    assert_eq!(held(case.decide_at(&state, 0, at, "low")), Hold::Dwell);
    let settled = at + Duration::from_secs(1);
    state.observe_resident(Some(handle), settled);
    assert!(matches!(
        case.decide_at(&state, 0, settled, "low"),
        Decision::Switch { .. }
    ));
    state.record_attempt(settled);
    let replaced = settled + Duration::from_secs(2);
    let replacement = ModelHandle::new(8);
    state.observe_resident(Some(replacement), replaced);
    let evidence: Vec<_> = case.records.iter().map(Some).collect();
    let decide_replacement = |at| {
        let who = ResidentView {
            handle: replacement,
            ..resident("low")
        };
        held(case.decide_with(&evidence, &state, 0, at, who))
    };
    assert_eq!(decide_replacement(replaced), Hold::Dwell);
    assert_eq!(
        decide_replacement(replaced + Duration::from_secs(1)),
        Hold::Cooldown
    );
    assert_eq!(
        decide_replacement(replaced + Duration::from_secs(6)),
        Hold::WindowBudget
    );
}

#[test]
fn missing_or_ambiguous_resident_clears_stale_pressure_and_restarts_dwell() {
    let now = Instant::now();
    let mut state = AdaptiveState::new(now);
    let handle = ModelHandle::new(7);
    let window = Duration::from_secs(60);
    state.observe_resident(Some(handle), now);
    state.defer_downshift(handle, now, window);
    assert!(state.deferred_for(handle, now, window));
    state.observe_resident(None, now + Duration::from_secs(1));
    assert!(!state.deferred_for(handle, now + Duration::from_secs(1), window));
    let again = now + Duration::from_secs(2);
    state.observe_resident(Some(handle), again);
    assert_eq!(state.entered, again);
    assert!(!state.deferred_for(handle, again, window));
    state.defer_downshift(handle, again, window);
    state.observe_resident(Some(ModelHandle::new(8)), again);
    assert!(!state.deferred_for(handle, again, window));
}

#[test]
fn downshift_must_recover_cold_load_within_operator_horizon() {
    let mut case = Case::new();
    case.records[0].p95_cold_load_ms = Some(400);
    // Current 200 ms, target 100 ms per request. Four requests only
    // break even; five achieve the configured 10% component-cost gain.
    for horizon in [1, 4] {
        case.policy.downshift_cost_horizon_requests = Some(horizon);
        assert_eq!(held(case.decide(9, "mid")), Hold::TransitionCost);
    }
    case.policy.downshift_cost_horizon_requests = Some(5);
    assert!(matches!(
        case.decide(9, "mid"),
        Decision::Switch { to_tier: 0, .. }
    ));
    case.policy.min_improvement_bps = 1001;
    assert_eq!(held(case.decide(9, "mid")), Hold::TransitionCost);
}

#[test]
fn cost_gate_does_not_invent_measurements_or_change_idle_escalation() {
    let mut case = Case::new();
    case.policy.downshift_cost_horizon_requests = Some(1);
    case.records[0].p95_cold_load_ms = None;
    assert_eq!(held(case.decide(9, "mid")), Hold::MissingEvidence);
    assert!(matches!(
        case.decide(0, "mid"),
        Decision::Switch { to_tier: 2, .. }
    ));
    case.records[0].p95_cold_load_ms = Some(400);
    case.policy.downshift_cost_horizon_requests = None;
    assert!(matches!(
        case.decide(9, "mid"),
        Decision::Switch { to_tier: 0, .. }
    ));
}

#[test]
fn cost_gate_rejects_break_even_even_with_zero_required_gain() {
    let mut case = Case::new();
    case.policy.min_improvement_bps = 0;
    case.policy.downshift_cost_horizon_requests = Some(4);
    case.records[0].p95_cold_load_ms = Some(400);
    assert_eq!(held(case.decide(9, "mid")), Hold::TransitionCost);
}
