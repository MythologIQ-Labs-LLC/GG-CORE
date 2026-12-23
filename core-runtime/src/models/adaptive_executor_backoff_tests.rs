//! Which attempts set the per-tier memory backoff (model-free, no
//! lifecycle): every failed step up, whatever the failure left behind.

use std::time::Instant;

use super::{MemoryState, SwitchOutcome, SwitchTrigger};
use crate::models::adaptive_test_fixtures::{
    policy, policy_value, three_tiers, with_host_memory, with_vram,
};

fn failures() -> Vec<SwitchOutcome> {
    vec![
        SwitchOutcome::RolledBack {
            cause: "c".into(),
            restored_handle: 1,
            kind: None,
        },
        SwitchOutcome::RollbackFailed {
            cause: "c".into(),
            rollback_error: "r".into(),
            kind: None,
        },
        SwitchOutcome::Unknown { reason: "u".into() },
    ]
}

/// The tier backed off after one attempt `from -> to`, with or without
/// memory gates.
fn backoff_after(
    gated: bool,
    (from, to): (usize, usize),
    trigger: SwitchTrigger,
    outcome: &SwitchOutcome,
) -> Option<usize> {
    let legacy = policy_value(three_tiers());
    let value = if gated {
        with_vram(with_host_memory(legacy))
    } else {
        legacy
    };
    let (mut state, now) = (MemoryState::default(), Instant::now());
    state.after_attempt(&policy(&value), (Some(from), to, trigger), outcome, now);
    assert!(state.backoff.iter().all(|(_, at)| *at == now));
    state.backoff.map(|(tier, _)| tier)
}

#[test]
fn a_step_up_ending_rolled_back_rollback_failed_or_unknown_backs_off_its_target() {
    for outcome in failures() {
        let idle = SwitchTrigger::QueueIdle;
        assert_eq!(
            backoff_after(true, (0, 1), idle, &outcome),
            Some(1),
            "{outcome:?}"
        );
        assert_eq!(backoff_after(true, (1, 2), idle, &outcome), Some(2));
        assert_eq!(
            backoff_after(false, (0, 1), idle, &outcome),
            None,
            "a legacy policy keeps no backoff: {outcome:?}"
        );
    }
}

#[test]
fn a_failed_step_down_or_an_unfinished_attempt_sets_no_backoff() {
    for outcome in failures() {
        for trigger in [SwitchTrigger::QueuePressure, SwitchTrigger::HostMemoryLow] {
            assert_eq!(
                backoff_after(true, (1, 0), trigger, &outcome),
                None,
                "{outcome:?}"
            );
        }
    }
    let pending = SwitchOutcome::ReleasePending {
        from_handle: 1,
        pending: 1,
    };
    for (step, trigger) in [
        ((0, 1), SwitchTrigger::QueueIdle),
        ((1, 0), SwitchTrigger::HostMemoryLow),
    ] {
        assert_eq!(backoff_after(true, step, trigger, &pending), None);
    }
}
