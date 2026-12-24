//! The last attempt's typed cause (#137 R3): written with the attempt under
//! one lock, preserved on holds, replaced by every attempt, cleared on reset.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::models::transition::{SwitchRefusal, TargetProfile};

fn configured() -> AdaptiveStatusCell {
    let cell = AdaptiveStatusCell::new();
    let tiers = vec!["low".to_string(), "high".to_string()];
    cell.configure(true, tiers, Duration::ZERO);
    cell
}

fn rolled(kind: Option<LoadCause>) -> StepOutcome {
    let outcome = SwitchOutcome::RolledBack {
        cause: "/models/high.gguf: sha256 abc... (never exposed)".into(),
        restored_handle: 7,
        kind,
    };
    StepOutcome::Attempted {
        to_tier: 1,
        outcome,
        trigger: SwitchTrigger::QueueIdle,
    }
}

fn failed(kind: Option<LoadCause>) -> StepOutcome {
    let outcome = SwitchOutcome::RollbackFailed {
        cause: "target".into(),
        rollback_error: "source".into(),
        kind,
    };
    StepOutcome::Attempted {
        to_tier: 1,
        outcome,
        trigger: SwitchTrigger::QueueIdle,
    }
}

fn switched() -> StepOutcome {
    let target = TargetProfile {
        backend: None,
        capabilities: Vec::new(),
    };
    let outcome = SwitchOutcome::Switched {
        from_handle: 1,
        to_handle: 2,
        release_ms: 0,
        load_ms: 0,
        target,
    };
    StepOutcome::Attempted {
        to_tier: 1,
        outcome,
        trigger: SwitchTrigger::QueueIdle,
    }
}

fn cause(cell: &AdaptiveStatusCell) -> Option<LastSwitchCause> {
    cell.snapshot_with_cause(Instant::now()).1
}

#[test]
fn rollback_outcomes_map_to_the_closed_codes() {
    let cell = configured();
    let now = Instant::now();
    let digest = Some(LoadCause::DigestMismatch);
    cell.record_step(&rolled(digest), Some("low".into()), now);
    assert_eq!(cause(&cell), Some(LastSwitchCause::TargetHashMismatch));
    cell.record_step(&rolled(None), Some("low".into()), now);
    assert_eq!(cause(&cell), Some(LastSwitchCause::Unknown));
    cell.record_step(&failed(digest), None, now);
    assert_eq!(cause(&cell), Some(LastSwitchCause::TargetHashMismatch));
    cell.record_step(&failed(None), None, now);
    assert_eq!(cause(&cell), Some(LastSwitchCause::Unknown));
}

#[test]
fn holds_preserve_and_later_attempts_replace_the_cause() {
    let cell = configured();
    let now = Instant::now();
    cell.record_step(&rolled(Some(LoadCause::DigestMismatch)), None, now);
    cell.record_step(&StepOutcome::Held(Hold::Cooldown), None, now);
    assert_eq!(cause(&cell), Some(LastSwitchCause::TargetHashMismatch));
    cell.record_step(&switched(), Some("high".into()), now);
    assert_eq!(cause(&cell), None, "a later success clears a stale cause");
    cell.record_step(&rolled(Some(LoadCause::DigestMismatch)), None, now);
    let refused = SwitchOutcome::Refused(SwitchRefusal::Busy);
    let step = StepOutcome::Attempted {
        to_tier: 1,
        outcome: refused,
        trigger: SwitchTrigger::QueueIdle,
    };
    cell.record_step(&step, None, now);
    assert_eq!(cause(&cell), None, "a refusal has no target failure");
}

#[test]
fn reset_and_clear_drop_the_cause() {
    let cell = configured();
    cell.record_step(
        &rolled(Some(LoadCause::DigestMismatch)),
        None,
        Instant::now(),
    );
    cell.configure(true, vec!["low".into()], Duration::ZERO);
    assert_eq!(cause(&cell), None);
    cell.record_step(
        &rolled(Some(LoadCause::DigestMismatch)),
        None,
        Instant::now(),
    );
    cell.clear();
    assert_eq!(cause(&cell), None);
    assert_eq!(cell.snapshot_with_cause(Instant::now()).0.last_switch, None);
}

/// Readers racing a writer always see an attempt paired with its own cause.
#[test]
fn concurrent_reads_never_pair_an_attempt_with_another_cause() {
    let cell = Arc::new(configured());
    let writer = {
        let cell = Arc::clone(&cell);
        std::thread::spawn(move || {
            for i in 0..2_000 {
                let step = if i % 2 == 0 {
                    rolled(Some(LoadCause::DigestMismatch))
                } else {
                    switched()
                };
                cell.record_step(&step, None, Instant::now());
            }
        })
    };
    while !writer.is_finished() {
        let (snapshot, cause) = cell.snapshot_with_cause(Instant::now());
        let outcome = snapshot.last_switch.map(|last| last.outcome);
        let consistent = match outcome.as_deref() {
            Some("rolled_back_unverified") => cause == Some(LastSwitchCause::TargetHashMismatch),
            _ => cause.is_none(),
        };
        assert!(consistent, "{outcome:?} paired with {cause:?}");
    }
    writer.join().unwrap();
}
