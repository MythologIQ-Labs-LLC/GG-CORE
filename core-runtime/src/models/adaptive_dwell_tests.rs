//! Dwell is measured from the first trusted observation of an exact resident
//! instance, not the adaptive loop's start or a switch attempt's start.
//! All elapsed times are supplied by the test; no sleeps or wall-clock races.

use std::time::{Duration, Instant};

use super::*;

/// Check hold reason using an explicit evaluation/observation timestamp.
async fn held_at(rig: &Rig, state: &mut ExecutorState, depth: usize, now: Instant, expected: Hold) {
    let outcome = adaptive_step(&rig.ctx, state, depth, now).await;
    assert!(
        matches!(outcome, StepOutcome::Held(ref hold) if *hold == expected),
        "expected {expected:?}, got {outcome:?}"
    );
}

#[tokio::test]
async fn dwell_starts_at_first_resident_not_controller_start() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    let rig = make_rig(&value, target(500, &fill('2')));
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    held_at(&rig, &mut state, 0, start, Hold::NoResidentTier).await;
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;

    let observed = start + Duration::from_secs(10);
    held_at(&rig, &mut state, 0, observed, Hold::Dwell).await;
    held_at(
        &rig,
        &mut state,
        0,
        observed + Duration::from_millis(999),
        Hold::Dwell,
    )
    .await;
    assert_eq!(rig.lc.get_handle("low").await, Some(low));
    let high = switched(
        adaptive_step(&rig.ctx, &mut state, 0, observed + Duration::from_secs(1)).await,
    );
    rig.fake.release(HIGH);
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
}

#[tokio::test]
async fn replacement_handle_restarts_dwell_with_or_without_observation_gap() {
    for gap in [false, true] {
        let mut value = two_tiers();
        value["dwell_ms"] = json!(1_000);
        let rig = make_rig(&value, target(500, &fill('2')));
        let first = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
        let start = Instant::now();
        let mut state = ExecutorState::new(start);
        held_at(&rig, &mut state, 2, start, Hold::Dwell).await;
        held_at(
            &rig,
            &mut state,
            2,
            start + Duration::from_secs(1),
            Hold::Steady,
        )
        .await;

        rig.lc.unload_expected("low", first).await.unwrap();
        assert!(rig.lc.wait_released("low", Duration::from_secs(2)).await.0);
        if gap {
            held_at(
                &rig,
                &mut state,
                0,
                start + Duration::from_secs(5),
                Hold::NoResidentTier,
            )
            .await;
        }
        let replacement = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
        assert_ne!(first, replacement);
        let observed = start + Duration::from_secs(10);
        held_at(&rig, &mut state, 0, observed, Hold::Dwell).await;
        held_at(
            &rig,
            &mut state,
            0,
            observed + Duration::from_millis(999),
            Hold::Dwell,
        )
        .await;
        assert_eq!(rig.lc.get_handle("low").await, Some(replacement));
        switched(
            adaptive_step(&rig.ctx, &mut state, 0, observed + Duration::from_secs(1)).await,
        );
        rig.fake.release(HIGH);
    }
}

#[tokio::test]
async fn switch_duration_is_not_counted_as_dwell_on_new_tier() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    let rig = make_rig(&value, target(500, &fill('2')));
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    held_at(&rig, &mut state, 0, start, Hold::Dwell).await;
    let high = switched(
        adaptive_step(&rig.ctx, &mut state, 0, start + Duration::from_secs(1)).await,
    );
    rig.fake.release(HIGH);

    // The next observation is delayed beyond the former attempt-based dwell
    // origin, modeling a slow switch without a sleep or timing-sensitive fake.
    let observed = start + Duration::from_secs(10);
    held_at(&rig, &mut state, 9, observed, Hold::Dwell).await;
    held_at(
        &rig,
        &mut state,
        9,
        observed + Duration::from_millis(999),
        Hold::Dwell,
    )
    .await;
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
    switched(adaptive_step(&rig.ctx, &mut state, 9, observed + Duration::from_secs(1)).await);
    rig.fake.release(LOW);
}

#[tokio::test]
async fn new_resident_dwell_keeps_attempt_cooldown_and_window_budget() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    value["cooldown_ms"] = json!(5_000);
    value["max_switches_per_window"] = json!(1);
    let rig = make_rig(&value, target(500, &fill('2')));
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    held_at(&rig, &mut state, 0, start, Hold::Dwell).await;
    let high = switched(
        adaptive_step(&rig.ctx, &mut state, 0, start + Duration::from_secs(1)).await,
    );
    rig.fake.release(HIGH);
    held_at(
        &rig,
        &mut state,
        9,
        start + Duration::from_secs(2),
        Hold::Dwell,
    )
    .await;
    held_at(
        &rig,
        &mut state,
        9,
        start + Duration::from_secs(3),
        Hold::Cooldown,
    )
    .await;
    held_at(
        &rig,
        &mut state,
        9,
        start + Duration::from_secs(6),
        Hold::WindowBudget,
    )
    .await;
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
}

#[tokio::test]
async fn ambiguous_resident_gap_restarts_dwell_even_for_same_handle() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    let rig = make_rig(&value, target(500, &fill('2')));
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    held_at(&rig, &mut state, 2, start, Hold::Dwell).await;
    held_at(
        &rig,
        &mut state,
        2,
        start + Duration::from_secs(1),
        Hold::Steady,
    )
    .await;
    let high = operator_load(&rig.lc, &rig.fake, HIGH, "high").await;
    held_at(
        &rig,
        &mut state,
        0,
        start + Duration::from_secs(5),
        Hold::AmbiguousResident,
    )
    .await;
    rig.lc.unload_expected("high", high).await.unwrap();
    assert!(rig.lc.wait_released("high", Duration::from_secs(2)).await.0);

    let observed = start + Duration::from_secs(10);
    held_at(&rig, &mut state, 0, observed, Hold::Dwell).await;
    assert_eq!(rig.lc.get_handle("low").await, Some(low));
    switched(adaptive_step(&rig.ctx, &mut state, 0, observed + Duration::from_secs(1)).await);
    rig.fake.release(HIGH);
}

#[tokio::test]
async fn rollback_does_not_inherit_elapsed_time_from_failed_attempt() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    let mut failing = target(500, &fill('2'));
    failing.prepare_err = Some("scripted prepare failure".into());
    let rig = make_rig(&value, failing);
    let original = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    held_at(&rig, &mut state, 0, start, Hold::Dwell).await;
    let outcome = adaptive_step(&rig.ctx, &mut state, 0, start + Duration::from_secs(1)).await;
    let StepOutcome::Attempted {
        outcome: SwitchOutcome::RolledBack { restored_handle, .. },
        ..
    } = outcome
    else {
        panic!("expected a rollback, got {outcome:?}");
    };
    rig.fake.release(LOW);
    let restored = ModelHandle::new(restored_handle);
    assert_ne!(original, restored);
    let observed = start + Duration::from_secs(10);
    held_at(&rig, &mut state, 0, observed, Hold::Dwell).await;
    assert_eq!(rig.lc.get_handle("low").await, Some(restored));
    rig.fake.set(HIGH, target(500, &fill('2')));
    switched(adaptive_step(&rig.ctx, &mut state, 0, observed + Duration::from_secs(1)).await);
    rig.fake.release(HIGH);
}
