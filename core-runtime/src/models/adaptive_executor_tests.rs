//! Adaptive execution over the real lifecycle and coordinator with the fake
//! preparer (model-free). Evidence and identities are synthetic.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::rebind_tests::Rebinding;
use super::support::*;
use super::*;
use crate::engine::InferenceEngine;
use crate::models::adaptive_controller::Hold;
use crate::models::adaptive_executor::{
    adaptive_step, AdaptiveContext, ExecutorState, StepOutcome,
};
use crate::models::adaptive_policy::LoadedAdaptivePolicy;
use crate::models::adaptive_test_fixtures::{binding, gguf_catalog, policy, policy_value, tier};
use crate::models::evidence_test_fixtures::{catalog, fill, text_workload, RecordSpec};

const LOW: &str = "models/low.gguf";
const HIGH: &str = "models/high.gguf";

fn two_tiers() -> Value {
    policy_value(vec![tier("low", '1'), tier("high", '2')])
}

struct Rig {
    lc: Arc<ModelLifecycle>,
    limits: crate::memory::ResourceLimits,
    fake: Arc<Fake>,
    ctx: AdaptiveContext,
}

/// low (300 B, q 6000, p95 100) and high (500 B, q 9000, p95 400), both
/// bound to synthetic inventories; the fake re-binding accepts.
fn make_rig(policy_json: &Value, high: Target) -> Rig {
    let (lc, limits, engine) = lifecycle_with_engine(1_000);
    let fake = Fake::with(&[(LOW, target(300, &fill('1'))), (HIGH, high)]);
    let workload = text_workload();
    let records = [
        RecordSpec::new('a', 6_000, 100),
        RecordSpec::new('5', 9_000, 400),
    ];
    let loaded = LoadedAdaptivePolicy {
        policy: policy(policy_json),
        catalog: catalog(&records, &workload),
        workload,
        tier_sets: vec![Some(binding('a')), Some(binding('5'))],
    };
    let ctx = context(&lc, &engine, &fake, loaded);
    Rig {
        lc,
        limits,
        fake,
        ctx,
    }
}

fn context(
    lc: &Arc<ModelLifecycle>,
    engine: &Arc<InferenceEngine>,
    fake: &Arc<Fake>,
    loaded: LoadedAdaptivePolicy,
) -> AdaptiveContext {
    AdaptiveContext {
        loaded,
        lifecycle: Arc::clone(lc),
        engine: Arc::clone(engine),
        preparer: Arc::new(Rebinding {
            inner: Arc::clone(fake),
            accept: true,
        }),
        compiled: gguf_catalog(),
        runtime_sha256: Some(fill('b')),
        environment_sha256: Some(fill('c')),
    }
}

async fn step(rig: &Rig, state: &mut ExecutorState, depth: usize) -> StepOutcome {
    adaptive_step(&rig.ctx, state, depth, Instant::now()).await
}

fn switched(outcome: StepOutcome) -> u64 {
    match outcome {
        StepOutcome::Attempted {
            outcome: SwitchOutcome::Switched { to_handle, .. },
            ..
        } => to_handle,
        other => panic!("expected a switch, got {other:?}"),
    }
}

#[tokio::test]
async fn low_high_low_uses_new_handles_and_returns_budget() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    let high = switched(step(&rig, &mut state, 0).await);
    rig.fake.release(HIGH);
    assert!(!rig.lc.is_loaded("low").await);
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
    assert_eq!(rig.limits.current_memory(), 500, "low's budget returned");
    assert_eq!(
        rig.lc.source(ModelHandle::new(high)).unwrap().artifact_set,
        Some(binding('5'))
    );
    let back = switched(step(&rig, &mut state, 9).await);
    rig.fake.release(LOW);
    assert!(!rig.lc.is_loaded("high").await);
    assert_eq!(rig.limits.current_memory(), 300, "high's budget returned");
    let handles = [low.id(), high, back];
    assert!(handles[0] != handles[1] && handles[1] != handles[2] && handles[0] != handles[2]);
    let source = rig
        .lc
        .source(ModelHandle::new(back))
        .expect("verified source");
    assert_eq!(source.sha256, fill('1'));
}

#[tokio::test]
async fn disabled_by_default_never_switches() {
    let mut value = two_tiers();
    value.as_object_mut().unwrap().remove("enabled");
    let rig = make_rig(&value, target(500, &fill('2')));
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    for depth in [0, 9] {
        let outcome = step(&rig, &mut state, depth).await;
        assert!(
            matches!(outcome, StepOutcome::Held(Hold::Disabled)),
            "{outcome:?}"
        );
    }
    assert_eq!(rig.lc.get_handle("low").await, Some(low));
}

#[tokio::test]
async fn dwell_and_cooldown_hold_after_a_switch() {
    let mut value = two_tiers();
    value["cooldown_ms"] = json!(60_000);
    let rig = make_rig(&value, target(500, &fill('2')));
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    switched(step(&rig, &mut state, 0).await);
    rig.fake.release(HIGH);
    let outcome = step(&rig, &mut state, 9).await;
    assert!(
        matches!(outcome, StepOutcome::Held(Hold::Cooldown)),
        "{outcome:?}"
    );
    assert!(rig.lc.is_loaded("high").await);

    let mut dwelling = two_tiers();
    dwelling["dwell_ms"] = json!(60_000);
    let rig = make_rig(&dwelling, target(500, &fill('2')));
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    let outcome = step(&rig, &mut state, 0).await;
    assert!(
        matches!(outcome, StepOutcome::Held(Hold::Dwell)),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn embedded_resident_without_custody_is_refused() {
    let rig = make_rig(&two_tiers(), target(500, &fill('2')));
    let meta = crate::models::ModelMetadata {
        name: "low".into(),
        size_bytes: 300,
    };
    rig.lc
        .load("low".into(), meta, Arc::new(Weights(300)))
        .await
        .unwrap();
    let mut state = ExecutorState::new(Instant::now());
    let outcome = step(&rig, &mut state, 0).await;
    assert!(
        matches!(outcome, StepOutcome::Held(Hold::UnverifiedCustody)),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn evidence_for_another_environment_is_refused() {
    let mut rig = make_rig(&two_tiers(), target(500, &fill('2')));
    rig.ctx.environment_sha256 = Some(fill('f'));
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    let outcome = step(&rig, &mut state, 0).await;
    assert!(
        matches!(outcome, StepOutcome::Held(Hold::MissingEvidence)),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn failed_or_substituted_target_rolls_back_to_the_verified_low_tier() {
    let mut failing = target(500, &fill('2'));
    failing.prepare_err = Some("scripted prepare failure".into());
    let substituted = target(500, &fill('7')); // not the pinned digest
    for high in [failing, substituted] {
        let rig = make_rig(&two_tiers(), high);
        operator_load(&rig.lc, &rig.fake, LOW, "low").await;
        let mut state = ExecutorState::new(Instant::now());
        let outcome = step(&rig, &mut state, 0).await;
        let StepOutcome::Attempted {
            outcome: SwitchOutcome::RolledBack {
                restored_handle, ..
            },
            ..
        } = outcome
        else {
            panic!("expected a rollback, got {outcome:?}")
        };
        rig.fake.release(LOW);
        assert!(!rig.lc.is_loaded("high").await);
        let restored = rig
            .lc
            .source(ModelHandle::new(restored_handle))
            .expect("low");
        assert_eq!(restored.sha256, fill('1'));
        assert_eq!(rig.limits.current_memory(), 300, "only low is charged");
    }
}

#[tokio::test]
async fn operator_reload_restarts_dwell_in_actual_executor() {
    let mut value = two_tiers();
    value["dwell_ms"] = json!(1_000);
    let rig = make_rig(&value, target(500, &fill('2')));
    let original = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let start = Instant::now();
    let mut state = ExecutorState::new(start);
    let observed = start + Duration::from_secs(10);

    // First observation starts dwell even when the controller is old.
    let first = adaptive_step(&rig.ctx, &mut state, 0, observed).await;
    assert!(matches!(first, StepOutcome::Held(Hold::Dwell)), "{first:?}");

    // The operator replaces the exact instance, without changing its ID.
    // No intervening empty-resident observation is needed to detect it.
    rig.lc.unload("low").await.expect("operator unload");
    assert_eq!(
        rig.lc.wait_released("low", Duration::from_secs(5)).await,
        (true, 0)
    );
    let replacement = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    assert_ne!(original, replacement);
    let later = observed + Duration::from_secs(10);
    let held = adaptive_step(&rig.ctx, &mut state, 0, later).await;
    assert!(matches!(held, StepOutcome::Held(Hold::Dwell)), "{held:?}");
    assert_eq!(rig.lc.get_handle("low").await, Some(replacement));
    assert_eq!(rig.limits.current_memory(), 300);

    let after_dwell = later + Duration::from_secs(1);
    let high = switched(adaptive_step(&rig.ctx, &mut state, 0, after_dwell).await);
    rig.fake.release(HIGH);
    assert!(!rig.lc.is_loaded("low").await);
    assert_eq!(rig.lc.get_handle("high").await.map(|h| h.id()), Some(high));
    assert_eq!(rig.limits.current_memory(), 500);
}

#[tokio::test]
async fn resident_policy_identity_mismatch_never_switches() {
    for mismatch in 0..5 {
        let mut rig = make_rig(&two_tiers(), target(500, &fill('2')));
        let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
        let mut source = rig.lc.source(low).expect("recorded source");
        source.artifact_set = Some(binding('a'));
        match mismatch {
            0 => source.relative_path = "models/alternate.gguf".into(),
            1 => source.sha256 = fill('7'),
            2 => source.backend = ModelBackend::Onnx,
            3 => {
                source.artifact_set = Some(binding('5'));
                rig.ctx.loaded.tier_sets[0] = Some(binding('a'));
                // Alternate evidence also permits escalation.
                rig.ctx.loaded.catalog = catalog(
                    &[
                        RecordSpec::new('5', 6_000, 100),
                        RecordSpec::new('a', 9_000, 400),
                    ],
                    &rig.ctx.loaded.workload,
                );
                rig.ctx.loaded.tier_sets[1] = Some(binding('a'));
            }
            4 => rig.ctx.loaded.tier_sets[0] = None,
            _ => unreachable!(),
        }
        assert!(rig.lc.record_source(low, source.clone()).await);
        let mut state = ExecutorState::new(Instant::now());
        let outcome = step(&rig, &mut state, 0).await;
        assert!(
            matches!(outcome, StepOutcome::Held(Hold::MissingEvidence)),
            "{outcome:?}"
        );
        assert_eq!(rig.lc.get_handle("low").await, Some(low));
        assert_eq!(rig.lc.source(low), Some(source));
        assert_eq!(rig.lc.count().await, 1);
        assert_eq!(rig.limits.current_memory(), 300);
        assert!(rig.fake.holders.lock().unwrap().is_empty());
    }
}
