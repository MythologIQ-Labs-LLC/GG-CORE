//! The step-up memory gate of the pure controller (model-free, synthetic
//! readings). Target mid needs 210 B + 100 B margin of host memory; the
//! VRAM delta low -> mid is 100 B + 10 B margin.

use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::models::adaptive_controller::Decision;
use crate::models::adaptive_test_fixtures::memory::{hold_of, room, MemoryCase, HANDLE};
use crate::models::adaptive_test_fixtures::{
    policy_value, three_tiers, with_host_memory, with_vram,
};

const HOLD: Duration = Duration::from_millis(5_000);

fn host_case() -> MemoryCase {
    MemoryCase::new(&with_host_memory(policy_value(three_tiers())))
}

fn vram_case() -> MemoryCase {
    MemoryCase::new(&with_vram(policy_value(three_tiers())))
}

/// Inputs whose room streak toward tier 1 is sustained at `start + HOLD`.
fn settled(case: &MemoryCase, host: Option<u64>, device: Option<u64>) -> (Instant, MemoryInputs) {
    let inputs = MemoryInputs {
        host_available: host,
        device_free: device,
        gpu_layers: Some(99),
        room: room(1, case.start, 2),
        ..MemoryInputs::default()
    };
    (case.start + HOLD, inputs)
}

fn up(case: &MemoryCase, at: Instant, memory: MemoryInputs) -> Decision {
    case.decide("low", 0, at, memory)
}

fn steps_up(decision: Decision) -> bool {
    matches!(
        decision,
        Decision::Switch {
            to_tier: 1,
            trigger: SwitchTrigger::QueueIdle,
            ..
        }
    )
}

#[test]
fn a_legacy_policy_ignores_every_memory_input() {
    let case = MemoryCase::new(&policy_value(three_tiers()));
    let hostile = MemoryInputs {
        host_available: Some(0),
        device_free: Some(0),
        gpu_layers: Some(99),
        low: crate::models::adaptive_test_fixtures::memory::low(case.start, 9),
        room: None,
        backoff: Some((1, case.start)),
    };
    assert!(steps_up(up(&case, case.start + HOLD, hostile)));
    let higher = case.decide("mid", 0, case.start + HOLD, hostile);
    assert!(matches!(higher, Decision::Switch { to_tier: 2, .. }));
}

#[test]
fn ram_gate_holds_below_and_passes_at_and_above_the_need() {
    let case = host_case();
    for (available, passes) in [(309, false), (310, true), (311, true), (49, false)] {
        let (at, inputs) = settled(&case, Some(available), None);
        let decision = up(&case, at, inputs);
        if passes {
            assert!(steps_up(decision), "{available} B must pass");
        } else {
            assert_eq!(hold_of(decision), Hold::HostMemory, "{available} B");
        }
    }
}

#[test]
fn an_unknown_host_reading_holds() {
    let case = host_case();
    let (at, inputs) = settled(&case, None, None);
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::HostMemoryUnknown);
}

/// The resident (110 B) gets no credit: with one, 200 B would pass.
#[test]
fn the_residents_bytes_are_not_credited_to_the_host_reading() {
    let case = host_case();
    for available in [200, 250, 309] {
        let (at, inputs) = settled(&case, Some(available), None);
        assert_eq!(hold_of(up(&case, at, inputs)), Hold::HostMemory);
    }
}

#[test]
fn an_overflowing_need_holds_even_at_the_largest_reading() {
    let mut case = host_case();
    case.records[1].resident_memory_bytes = u64::MAX;
    let (at, inputs) = settled(&case, Some(u64::MAX), None);
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::HostMemory);
    case.records[1].resident_memory_bytes = u64::MAX - 110;
    let (_, inputs) = settled(&case, Some(u64::MAX), None);
    let next = &case.records[1];
    assert_eq!(room_check(&case.policy, &inputs, 0, 1, next), Ok(()));
}

#[test]
fn vram_gate_holds_below_and_passes_at_the_delta_plus_margin() {
    let case = vram_case();
    for (free, expected) in [
        (Some(109), Some(Hold::DeviceMemory)),
        (Some(110), None),
        (Some(u64::MAX), None),
        (None, Some(Hold::DeviceMemoryUnknown)),
    ] {
        let (at, inputs) = settled(&case, None, free);
        let decision = up(&case, at, inputs);
        match expected {
            Some(hold) => assert_eq!(hold_of(decision), hold, "{free:?}"),
            None => assert!(steps_up(decision), "{free:?} must pass"),
        }
    }
}

#[test]
fn vram_gate_order_unresolved_unknown_zero_off_mismatch_unknown() {
    let case = vram_case();
    let (at, mut inputs) = settled(&case, None, Some(u64::MAX));
    inputs.gpu_layers = None;
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::DeviceMemoryUnknown);
    inputs.gpu_layers = Some(98);
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::DeviceMemoryUnknown);
    inputs.gpu_layers = Some(0);
    inputs.device_free = None;
    assert!(steps_up(up(&case, at, inputs)), "zero layers: gate off");
    assert!(!device_read_wanted(&case.policy, None));
    assert!(!device_read_wanted(&case.policy, Some(0)));
    assert!(!device_read_wanted(&case.policy, Some(98)));
    assert!(device_read_wanted(&case.policy, Some(99)));
    assert!(!device_read_wanted(&host_case().policy, Some(99)));
}

/// No gate applies: no settle time, no backoff, no reading, as a legacy
/// policy. With a host gate the settle time and the backoff remain.
#[test]
fn a_vram_only_policy_at_zero_layers_steps_up_like_a_legacy_policy() {
    let case = vram_case();
    let bare = MemoryInputs {
        gpu_layers: Some(0),
        backoff: Some((1, case.start)),
        ..MemoryInputs::default()
    };
    assert!(steps_up(up(&case, case.start, bare)));
    let both = MemoryCase::new(&with_vram(with_host_memory(policy_value(three_tiers()))));
    let mut inputs = bare;
    (inputs.host_available, inputs.backoff) = (Some(310), None);
    assert_eq!(hold_of(up(&both, both.start, inputs)), Hold::MemorySettling);
    inputs.backoff = Some((1, both.start));
    assert_eq!(hold_of(up(&both, both.start, inputs)), Hold::MemoryBackoff);
}

#[test]
fn both_gates_must_pass_when_both_are_configured() {
    let case = MemoryCase::new(&with_vram(with_host_memory(policy_value(three_tiers()))));
    let (at, inputs) = settled(&case, Some(310), Some(110));
    assert!(steps_up(up(&case, at, inputs)));
    let (_, short_ram) = settled(&case, Some(309), Some(110));
    assert_eq!(hold_of(up(&case, at, short_ram)), Hold::HostMemory);
    let (_, short_vram) = settled(&case, Some(310), Some(109));
    assert_eq!(hold_of(up(&case, at, short_vram)), Hold::DeviceMemory);
}

#[test]
fn room_must_be_sustained_for_two_samples_and_the_hold_time() {
    let case = host_case();
    let (at, mut inputs) = settled(&case, Some(1_000), None);
    inputs.room = None;
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::MemorySettling);
    inputs.room = room(1, case.start, 1);
    let much_later = at + Duration::from_secs(60);
    assert_eq!(
        hold_of(up(&case, much_later, inputs)),
        Hold::MemorySettling,
        "one sample is never sustained"
    );
    inputs.room = room(1, case.start, 2);
    let early = case.start + Duration::from_millis(4_999);
    assert_eq!(hold_of(up(&case, early, inputs)), Hold::MemorySettling);
    assert!(steps_up(up(&case, at, inputs)), "elapsed == hold passes");
}

#[test]
fn a_streak_for_another_resident_or_target_does_not_count() {
    let case = host_case();
    let (at, mut inputs) = settled(&case, Some(1_000), None);
    inputs.room = room(2, case.start, 9);
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::MemorySettling);
    inputs.room = Some(RoomStreak {
        handle: ModelHandle::new(HANDLE + 1),
        target: 1,
        since: case.start,
        samples: 9,
    });
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::MemorySettling);
}

#[test]
fn backoff_is_per_tier_holds_for_one_window_and_expires() {
    let mut value = with_host_memory(policy_value(three_tiers()));
    value["window_ms"] = json!(10_000);
    let case = MemoryCase::new(&value);
    let (at, mut inputs) = settled(&case, Some(1_000), None);
    inputs.backoff = Some((1, case.start));
    assert_eq!(hold_of(up(&case, at, inputs)), Hold::MemoryBackoff);
    let last = case.start + Duration::from_millis(9_999);
    assert_eq!(hold_of(up(&case, last, inputs)), Hold::MemoryBackoff);
    let expired = case.start + Duration::from_millis(10_000);
    assert!(steps_up(up(&case, expired, inputs)));
    inputs.backoff = Some((2, case.start));
    assert!(steps_up(up(&case, at, inputs)), "another tier's backoff");
    inputs.backoff = Some((1, case.start));
    inputs.host_available = Some(0);
    assert_eq!(
        hold_of(up(&case, at, inputs)),
        Hold::MemoryBackoff,
        "backoff is reported before the size check"
    );
}

#[test]
fn a_step_down_is_never_blocked_by_a_reading() {
    let case = MemoryCase::new(&with_vram(with_host_memory(policy_value(three_tiers()))));
    let blind = MemoryInputs::default();
    let decision = case.decide("mid", 4, case.start, blind);
    assert!(matches!(
        decision,
        Decision::Switch {
            to_tier: 0,
            trigger: SwitchTrigger::QueuePressure,
            ..
        }
    ));
}
