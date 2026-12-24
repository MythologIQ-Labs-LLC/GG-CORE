//! Memory step-down precedence, planning and the window slot (model-free,
//! synthetic readings). Footprints: low 110 B, mid 210 B, high 410 B.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;
use crate::models::adaptive_controller::{Decision, MemoryInputs};
use crate::models::adaptive_test_fixtures::memory::{hold_of, low, room, MemoryCase, HANDLE};
use crate::models::adaptive_test_fixtures::{policy_value, three_tiers, with_host_memory};
use crate::models::registry::ModelHandle;

const HOLD: Duration = Duration::from_millis(5_000);

fn gated() -> Value {
    with_host_memory(policy_value(three_tiers()))
}

/// Host memory low on two samples since `start`; evaluated at `start + HOLD`.
fn low_inputs(case: &MemoryCase) -> (Instant, MemoryInputs) {
    let inputs = MemoryInputs {
        host_available: Some(10),
        low: low(case.start, 2),
        ..MemoryInputs::default()
    };
    (case.start + HOLD, inputs)
}

fn switch_of(decision: Decision) -> (usize, SwitchTrigger) {
    match decision {
        Decision::Switch {
            to_tier, trigger, ..
        } => (to_tier, trigger),
        Decision::Hold(hold) => panic!("expected a switch, held {hold:?}"),
    }
}

#[test]
fn a_sustained_low_streak_steps_down_before_any_queue_signal() {
    let mut case = MemoryCase::new(&gated());
    let (at, inputs) = low_inputs(&case);
    let down = (0, SwitchTrigger::HostMemoryLow);
    assert_eq!(switch_of(case.decide("mid", 0, at, inputs)), down);
    assert_eq!(switch_of(case.decide("mid", 2, at, inputs)), down);
    case.active_work = 3;
    case.other_pending = 2;
    assert_eq!(switch_of(case.decide("mid", 0, at, inputs)), down);
    assert_eq!(switch_of(case.decide("high", 0, at, inputs)).0, 1);
    assert_eq!(
        hold_of(case.decide("low", 0, at, inputs)),
        Hold::AtBottomTier
    );
}

#[test]
fn a_streak_that_is_short_single_or_foreign_does_not_step_down() {
    let case = MemoryCase::new(&gated());
    let (at, mut inputs) = low_inputs(&case);
    let early = case.start + Duration::from_millis(4_999);
    assert_eq!(hold_of(case.decide("mid", 2, early, inputs)), Hold::Steady);
    inputs.low = low(case.start, 1);
    assert_eq!(hold_of(case.decide("mid", 2, at, inputs)), Hold::Steady);
    inputs.low = Some(crate::models::adaptive_controller::memory_gate::LowStreak {
        handle: ModelHandle::new(HANDLE + 1),
        since: case.start,
        samples: 9,
    });
    assert_eq!(hold_of(case.decide("mid", 2, at, inputs)), Hold::Steady);
    inputs.low = None;
    assert_eq!(hold_of(case.decide("mid", 2, at, inputs)), Hold::Steady);
}

#[test]
fn a_memory_step_down_obeys_dwell_cooldown_and_the_window() {
    let mut value = gated();
    value["dwell_ms"] = json!(6_000);
    let case = MemoryCase::new(&value);
    let (at, inputs) = low_inputs(&case);
    assert_eq!(hold_of(case.decide("mid", 0, at, inputs)), Hold::Dwell);

    let mut value = gated();
    value["cooldown_ms"] = json!(60_000);
    value["max_switches_per_window"] = json!(2);
    let mut case = MemoryCase::new(&value);
    let (at, inputs) = low_inputs(&case);
    case.state.record_attempt(case.start);
    assert_eq!(hold_of(case.decide("mid", 0, at, inputs)), Hold::Cooldown);
    let later = case.start + Duration::from_millis(61_000);
    case.state.record_attempt(later);
    let after = later + Duration::from_millis(61_000);
    let hold = hold_of(case.decide("mid", 0, after, inputs));
    assert_eq!(hold, Hold::WindowBudget);
}

#[test]
fn a_memory_step_down_needs_a_smaller_footprint_not_a_faster_tier() {
    let mut case = MemoryCase::new(&gated());
    case.records[0].p95_inference_ms = 190; // only 5% faster than mid
    let (at, inputs) = low_inputs(&case);
    let down = (0, SwitchTrigger::HostMemoryLow);
    assert_eq!(switch_of(case.decide("mid", 0, at, inputs)), down);
    let no_streak = MemoryInputs::default();
    let queued = case.decide("mid", 4, at, no_streak);
    assert_eq!(hold_of(queued), Hold::BelowImprovement);
    case.state
        .defer_downshift(ModelHandle::new(HANDLE), at, case.policy.window());
    let deferred = case.decide("mid", 0, at, no_streak);
    assert_eq!(hold_of(deferred), Hold::BelowImprovement);
}

#[test]
fn no_memory_gain_holds_and_does_not_pre_empt_the_queue() {
    let mut case = MemoryCase::new(&gated());
    case.records[0].resident_memory_bytes = 200; // same footprint as mid
    let (at, inputs) = low_inputs(&case);
    assert_eq!(
        hold_of(case.decide("mid", 2, at, inputs)),
        Hold::NoMemoryGain
    );
    assert_eq!(
        hold_of(case.decide("mid", 0, at, inputs)),
        Hold::NoMemoryGain
    );
    let pressure = (0, SwitchTrigger::QueuePressure);
    assert_eq!(switch_of(case.decide("mid", 4, at, inputs)), pressure);
    case.records[0].resident_memory_bytes = 300; // larger than mid
    assert_eq!(
        hold_of(case.decide("mid", 2, at, inputs)),
        Hold::NoMemoryGain
    );
}

#[test]
fn a_memory_step_down_is_still_refused_by_the_planner_gates() {
    let held = |case: &MemoryCase| {
        let (at, inputs) = low_inputs(case);
        hold_of(case.decide("mid", 0, at, inputs))
    };
    let mut floor = gated();
    floor["quality_floor_bps"] = json!(7_000);
    assert!(matches!(held(&MemoryCase::new(&floor)), Hold::Planner(_)));
    let mut ceiling = gated();
    ceiling["max_candidate_p95_ms"] = json!(99);
    assert_eq!(held(&MemoryCase::new(&ceiling)), Hold::CandidateLatency);
    let mut unverified = MemoryCase::new(&gated());
    unverified.missing = Some(0);
    assert_eq!(held(&unverified), Hold::MissingEvidence);
}

#[test]
fn an_idle_step_up_leaves_the_last_window_slot_to_a_step_down() {
    let mut value = gated();
    value["max_switches_per_window"] = json!(2);
    let mut case = MemoryCase::new(&value);
    let at = case.start + HOLD;
    let roomy = MemoryInputs {
        host_available: Some(10_000),
        room: room(1, case.start, 2),
        ..MemoryInputs::default()
    };
    let first = switch_of(case.decide("low", 0, at, roomy));
    assert_eq!(first, (1, SwitchTrigger::QueueIdle), "first slot is free");
    case.state.record_attempt(case.start);
    assert_eq!(
        hold_of(case.decide("low", 0, at, roomy)),
        Hold::WindowBudget
    );
    let (_, low_now) = low_inputs(&case);
    let memory = switch_of(case.decide("mid", 0, at, low_now));
    assert_eq!(
        memory,
        (0, SwitchTrigger::HostMemoryLow),
        "takes the last slot"
    );
    let queue = switch_of(case.decide("mid", 4, at, MemoryInputs::default()));
    assert_eq!(
        queue,
        (0, SwitchTrigger::QueuePressure),
        "takes the last slot"
    );

    let mut legacy = policy_value(three_tiers());
    legacy["max_switches_per_window"] = json!(2);
    let mut case = MemoryCase::new(&legacy);
    case.state.record_attempt(case.start);
    let idle = switch_of(case.decide("low", 0, at, MemoryInputs::default()));
    assert_eq!(idle, (1, SwitchTrigger::QueueIdle), "legacy may take it");
}

#[test]
fn queue_signals_report_their_trigger() {
    let case = MemoryCase::new(&policy_value(three_tiers()));
    let none = MemoryInputs::default();
    let up = switch_of(case.decide("low", 0, case.start, none));
    assert_eq!(up, (1, SwitchTrigger::QueueIdle));
    let down = switch_of(case.decide("mid", 9, case.start, none));
    assert_eq!(down, (0, SwitchTrigger::QueuePressure));
}
