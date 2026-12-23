//! Memory step down, anti-flap backoff and the reported readings over the
//! real lifecycle with the fake preparer (model-free). The policy window is
//! 600 000 ms; host memory is low below 50 B.

use std::time::{Duration, Instant};

use serde_json::json;

use super::super::adaptive_tests::two_tiers;
use super::super::support::*;
use super::super::*;
use super::{good_high, host_policy, memory_rig};
use crate::models::adaptive_controller::{Hold, SwitchTrigger};
use crate::models::adaptive_executor::MemoryReport;
use crate::models::adaptive_runtime::status::AdaptiveStatusCell;
use crate::models::adaptive_test_fixtures::{with_host_memory, with_vram};
use crate::models::evidence_test_fixtures::fill;

const WINDOW_MS: u64 = 600_000;

fn failing_high() -> Target {
    let mut high = target(500, &fill('2'));
    high.prepare_err = Some("scripted prepare failure".into());
    high
}

/// Availability of `low - 1` plus the 200 B the step down freed must not
/// step straight back up, and neither must ample room, for one window.
#[tokio::test]
async fn a_memory_step_down_backs_off_the_tier_it_left_for_one_window() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 49).await;
    assert_eq!(rig.held(0, 0).await, Hold::AtTopTier);
    let down = (0, SwitchTrigger::HostMemoryLow);
    assert_eq!(rig.switched(0, 5_000).await, down);
    rig.readings.set_host(Some(49 + 200));
    assert_eq!(rig.held(0, 6_000).await, Hold::MemoryBackoff);
    rig.readings.set_host(Some(10_000));
    assert_eq!(rig.held(0, 7_000).await, Hold::MemoryBackoff);
    assert_eq!(rig.held(0, 12_000).await, Hold::MemoryBackoff);
    let last = 5_000 + WINDOW_MS - 1;
    assert_eq!(rig.held(0, last).await, Hold::MemoryBackoff);
    let up = (1, SwitchTrigger::QueueIdle);
    assert_eq!(rig.switched(0, last + 1).await, up);
}

#[tokio::test]
async fn a_rolled_back_step_up_backs_off_its_target_for_one_window() {
    let mut rig = memory_rig(&host_policy(), failing_high(), "low", 10_000).await;
    assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
    let (to_tier, trigger, outcome) = rig.attempt(0, 5_000).await;
    assert_eq!((to_tier, trigger), (1, SwitchTrigger::QueueIdle));
    assert!(
        matches!(outcome, SwitchOutcome::RolledBack { .. }),
        "{outcome:?}"
    );
    assert_eq!(rig.held(0, 6_000).await, Hold::MemoryBackoff);
    assert_eq!(rig.held(0, 20_000).await, Hold::MemoryBackoff);
    let last = 5_000 + WINDOW_MS - 1;
    assert_eq!(rig.held(0, last).await, Hold::MemoryBackoff);
    let (to_tier, _, _) = rig.attempt(0, last + 1).await;
    assert_eq!(to_tier, 1, "the backoff expires");
}

#[tokio::test]
async fn a_legacy_policy_retries_after_cooldown_following_a_rollback() {
    let mut legacy = two_tiers();
    legacy["cooldown_ms"] = json!(1_000);
    let mut rig = memory_rig(&legacy, failing_high(), "low", 0).await;
    let (_, _, outcome) = rig.attempt(0, 0).await;
    assert!(
        matches!(outcome, SwitchOutcome::RolledBack { .. }),
        "{outcome:?}"
    );
    assert_eq!(rig.held(0, 999).await, Hold::Cooldown);
    let (to_tier, trigger, _) = rig.attempt(0, 1_000).await;
    assert_eq!((to_tier, trigger), (1, SwitchTrigger::QueueIdle));
    assert_eq!(rig.readings.calls(), (0, 0));
}

#[tokio::test]
async fn a_queue_pressure_downshift_sets_no_backoff() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10_000).await;
    let down = (0, SwitchTrigger::QueuePressure);
    assert_eq!(rig.switched(9, 0).await, down);
    assert_eq!(rig.held(0, 1_000).await, Hold::MemorySettling);
    let up = (1, SwitchTrigger::QueueIdle);
    assert_eq!(rig.switched(0, 6_000).await, up);
}

#[tokio::test]
async fn an_unknown_reading_clears_the_low_streak() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10).await;
    assert_eq!(rig.held(0, 0).await, Hold::AtTopTier);
    rig.readings.set_host(None);
    assert_eq!(rig.held(0, 3_000).await, Hold::AtTopTier);
    assert_eq!(rig.state.memory.report(), MemoryReport::default());
    rig.readings.set_host(Some(10));
    assert_eq!(rig.held(0, 6_000).await, Hold::AtTopTier);
    assert_eq!(rig.state.memory.report().memory_low_ms, Some(0));
    assert_eq!(rig.held(0, 10_999).await, Hold::AtTopTier);
    let down = (0, SwitchTrigger::HostMemoryLow);
    assert_eq!(rig.switched(0, 11_000).await, down);
}

#[tokio::test]
async fn a_recovered_reading_cancels_a_pending_memory_step_down() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10).await;
    assert_eq!(rig.held(0, 0).await, Hold::AtTopTier);
    rig.readings.set_host(Some(50));
    assert_eq!(rig.held(0, 5_000).await, Hold::AtTopTier, "50 B is not low");
    assert_eq!(rig.state.memory.report().memory_low_ms, None);
}

#[tokio::test]
async fn readings_reach_the_report_and_the_status_and_clear_on_an_early_return() {
    let policy = with_vram(with_host_memory(two_tiers()));
    let mut rig = memory_rig(&policy, good_high(), "low", 10).await;
    rig.readings.set_device(Some(777));
    rig.held(0, 0).await;
    let outcome = rig.step(0, 3_000).await;
    let report = rig.state.memory.report();
    let expected = MemoryReport {
        host_available_bytes: Some(10),
        device_free_bytes: Some(777),
        memory_low_ms: Some(3_000),
    };
    assert_eq!(report, expected);
    let cell = AdaptiveStatusCell::new();
    cell.configure(true, vec!["low".into(), "high".into()], Duration::ZERO);
    cell.record_step_with(&outcome, Some("low".into()), Instant::now(), report);
    let status = cell.snapshot(Instant::now());
    assert_eq!(status.memory_low_ms, Some(3_000));
    assert_eq!(status.host_available_bytes, Some(10));
    assert_eq!(status.device_free_bytes, Some(777));
    assert_eq!(status.last_decision.as_deref(), Some("host_memory"));

    rig.rig.lc.unload("low").await.expect("unload");
    let gap = rig.step(0, 4_000).await;
    assert_eq!(rig.state.memory.report(), MemoryReport::default());
    cell.record_step_with(&gap, None, Instant::now(), rig.state.memory.report());
    let status = cell.snapshot(Instant::now());
    assert_eq!(status.memory_low_ms, None);
    assert_eq!(status.host_available_bytes, None);
    assert_eq!(status.last_decision.as_deref(), Some("no_resident_tier"));
}

/// Custody is checked before the memory rule: an embedded resident is not
/// stepped down however long host memory stays low.
#[tokio::test]
async fn a_memory_step_down_is_refused_on_unverified_custody() {
    let mut rig = memory_rig(&host_policy(), good_high(), "low", 10).await;
    rig.rig.lc.unload("low").await.expect("unload");
    let meta = crate::models::ModelMetadata {
        name: "high".into(),
        size_bytes: 300,
    };
    let embedded = std::sync::Arc::new(Weights(300));
    rig.rig
        .lc
        .load("high".into(), meta, embedded)
        .await
        .unwrap();
    assert_eq!(rig.held(0, 0).await, Hold::UnverifiedCustody);
    assert_eq!(rig.held(0, 5_000).await, Hold::UnverifiedCustody);
    assert_eq!(rig.held(0, 60_000).await, Hold::UnverifiedCustody);
    assert_eq!(rig.state.memory.report().memory_low_ms, Some(60_000));
    assert!(rig.rig.lc.is_loaded("high").await, "nothing was unloaded");
}
