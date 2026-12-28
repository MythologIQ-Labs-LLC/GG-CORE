//! A resident that arrives already bound to an artifact set must still be
//! exactly its policy tier (path, digest and boot-verified inventory) before
//! that tier's evidence applies (#137 L3 plan, 2026-12-21). Model-free; every
//! identity is synthetic. Every evaluation runs at queue depth 0 (upshift).

use std::sync::Arc;
use std::time::Instant;

use super::adaptive_tests::{make_rig, make_rig_with, step, switched, two_tiers, Rig, HIGH, LOW};
use super::rebind_tests::Rebinding;
use super::support::*;
use super::*;
use crate::models::adaptive_controller::Hold;
use crate::models::adaptive_executor::{ExecutorState, StepOutcome};
use crate::models::adaptive_test_fixtures::binding;
use crate::models::evidence_test_fixtures::{fill, RecordSpec};

/// Operator-load the low weights as `low`, then record a pre-bound source
/// with the given path, digest and artifact-set digest for that handle.
async fn resident_with(rig: &Rig, path: &str, digest: char, set: char) -> ModelHandle {
    let handle = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut source = rig.lc.source(handle).expect("operator source");
    source.relative_path = path.into();
    source.sha256 = fill(digest);
    source.artifact_set = Some(binding(set));
    assert!(rig.lc.record_source(handle, source).await);
    handle
}

async fn assert_held_without_evidence(rig: &Rig, low: ModelHandle, set: char) {
    let mut state = ExecutorState::new(Instant::now());
    for _ in 0..3 {
        let outcome = step(rig, &mut state, 0).await;
        assert!(
            matches!(outcome, StepOutcome::Held(Hold::MissingEvidence)),
            "{outcome:?}"
        );
    }
    assert_eq!(rig.lc.get_handle("low").await, Some(low));
    assert!(!rig.lc.is_loaded("high").await);
    let recorded = rig.lc.source(low).expect("record kept");
    assert_eq!(recorded.artifact_set_sha256(), Some(fill(set).as_str()));
}

/// low (set 'a', q 6000), high (set '5', q 9000) and a third, poor set 'c'.
fn rig_with_third_set(accept_rebind: bool) -> Rig {
    let records = [
        RecordSpec::new('a', 6_000, 100),
        RecordSpec::new('5', 9_000, 400),
        RecordSpec::new('c', 1_000, 100),
    ];
    let sets = vec![Some(binding('a')), Some(binding('5'))];
    let mut rig = make_rig_with(&two_tiers(), target(500, &fill('2')), &records, sets);
    rig.ctx.preparer = Arc::new(Rebinding {
        inner: Arc::clone(&rig.fake),
        accept: accept_rebind,
    });
    rig
}

#[tokio::test]
async fn another_tiers_weights_and_inventory_under_this_id_get_no_evidence() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    let low = resident_with(&rig, HIGH, '2', '5').await;
    assert_held_without_evidence(&rig, low, '5').await;
}

#[tokio::test]
async fn this_tiers_inventory_with_another_tiers_weights_gets_no_evidence() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    let low = resident_with(&rig, HIGH, '2', 'a').await;
    assert_held_without_evidence(&rig, low, 'a').await;
}

#[tokio::test]
async fn own_weights_under_another_inventory_hold_when_rebinding_is_refused() {
    let rig = rig_with_third_set(false);
    let low = resident_with(&rig, LOW, '1', 'c').await;
    assert_held_without_evidence(&rig, low, 'c').await;
}

#[tokio::test]
async fn own_weights_under_another_inventory_are_rebound_to_the_tier() {
    // Set 'd' has no evidence: only a successful re-binding to the tier's
    // inventory ('a') can produce the switch.
    let rig = rig_with_third_set(true);
    resident_with(&rig, LOW, '1', 'd').await;
    let mut state = ExecutorState::new(Instant::now());
    let high = switched(step(&rig, &mut state, 0).await);
    rig.fake.release(HIGH);
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
}

#[tokio::test]
async fn prebound_resident_of_a_tier_without_inventory_gets_no_evidence() {
    let records = [
        RecordSpec::new('a', 6_000, 100),
        RecordSpec::new('5', 9_000, 400),
    ];
    let sets = vec![None, Some(binding('5'))];
    let rig = make_rig_with(&two_tiers(), target(500, &fill('2')), &records, sets);
    let low = resident_with(&rig, LOW, '1', 'a').await;
    assert_held_without_evidence(&rig, low, 'a').await;
}

#[tokio::test]
async fn prebound_to_its_own_tier_still_switches() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    resident_with(&rig, LOW, '1', 'a').await;
    let mut state = ExecutorState::new(Instant::now());
    let high = switched(step(&rig, &mut state, 0).await);
    rig.fake.release(HIGH);
    assert!(!rig.lc.is_loaded("low").await);
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
    assert_eq!(rig.limits.current_memory(), 500, "low's budget returned");
}

#[tokio::test]
async fn non_gguf_resident_with_matching_path_digest_and_inventory_gets_no_evidence() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    let low = resident_with(&rig, LOW, '1', 'a').await;
    let mut source = rig.lc.source(low).expect("recorded source");
    source.backend = ModelBackend::Onnx;
    assert!(rig.lc.record_source(low, source).await);
    assert_held_without_evidence(&rig, low, 'a').await;
}
