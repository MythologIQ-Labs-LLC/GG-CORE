//! When the device is read (model-free, fake preparer, counting readings):
//! only on an evaluation that could decide an idle step up, at most once
//! per second, and never at zero GPU layers. The VRAM delta low -> high is
//! 100 B + 10 B margin; the resolved layer count is the measured 99.

use std::time::Duration;

use serde_json::{json, Value};

use super::super::adaptive_tests::two_tiers;
use super::super::support::*;
use super::super::*;
use super::{good_high, memory_rig, replace_resident, MemoryRig};
use crate::models::adaptive_controller::{AdaptiveSignals, Hold, MemoryInputs, SwitchTrigger};
use crate::models::adaptive_executor::{adaptive_step_signals_at, StepOutcome};
use crate::models::adaptive_test_fixtures::with_vram;
use crate::models::evidence_test_fixtures::fill;

fn vram_policy() -> Value {
    with_vram(two_tiers())
}

fn failing_high() -> Target {
    let mut high = target(500, &fill('2'));
    high.prepare_err = Some("scripted prepare failure".into());
    high
}

/// A VRAM-gated rig whose device has room for the step up to high.
async fn roomy(policy: &Value, high: Target, resident: &str) -> MemoryRig {
    let rig = memory_rig(policy, high, resident, 0).await;
    rig.readings.set_device(Some(110));
    rig
}

/// One evaluation of an idle matching queue with other work around.
async fn busy(rig: &mut MemoryRig, ms: u64, other_pending: usize, active_work: usize) -> Hold {
    let signals = AdaptiveSignals {
        now: rig.start + Duration::from_millis(ms),
        queue_depth: 0,
        oldest_wait_ms: 0,
        other_pending,
        active_work,
        memory: MemoryInputs::default(),
    };
    match adaptive_step_signals_at(&rig.rig.ctx, &mut rig.state, signals, None).await {
        StepOutcome::Held(hold) => hold,
        other => panic!("expected a hold, got {other:?}"),
    }
}

#[tokio::test]
async fn a_vram_only_policy_at_zero_layers_steps_up_like_a_legacy_policy() {
    let mut rig = roomy(&vram_policy(), good_high(), "low").await;
    rig.rig.ctx.gpu_layers = Some(0);
    let up = (1, SwitchTrigger::QueueIdle);
    assert_eq!(rig.switched(0, 0).await, up, "no settle time");
    assert_eq!(rig.readings.calls(), (0, 0));

    let mut cooling = vram_policy();
    cooling["cooldown_ms"] = json!(1_000);
    let mut rig = roomy(&cooling, failing_high(), "low").await;
    rig.rig.ctx.gpu_layers = Some(0);
    let (_, _, outcome) = rig.attempt(0, 0).await;
    assert!(
        matches!(outcome, SwitchOutcome::RolledBack { .. }),
        "{outcome:?}"
    );
    assert_eq!(rig.held(0, 999).await, Hold::Cooldown);
    let (to_tier, trigger, _) = rig.attempt(0, 1_000).await;
    assert_eq!((to_tier, trigger), up, "no backoff: retried after cooldown");
    assert_eq!(rig.readings.calls(), (0, 0));
}

#[tokio::test]
async fn the_device_is_not_read_while_the_queue_or_other_work_is_busy() {
    let mut rig = roomy(&vram_policy(), good_high(), "low").await;
    assert_eq!(rig.held(2, 0).await, Hold::Steady);
    assert_eq!(rig.held(9, 100).await, Hold::AtBottomTier);
    assert_eq!(busy(&mut rig, 200, 1, 0).await, Hold::BusyOtherWork);
    assert_eq!(busy(&mut rig, 300, 0, 1).await, Hold::BusyOtherWork);
    assert_eq!(rig.readings.calls(), (0, 0));
    assert_eq!(rig.held(0, 400).await, Hold::MemorySettling);
    assert_eq!(rig.readings.calls(), (0, 1), "idle: read");
    // A busy evaluation takes no reading and ends the room streak.
    assert_eq!(busy(&mut rig, 3_000, 0, 1).await, Hold::BusyOtherWork);
    assert_eq!(rig.held(0, 5_400).await, Hold::MemorySettling);
    assert_eq!(rig.held(0, 8_399).await, Hold::MemorySettling);
    assert_eq!(rig.switched(0, 10_400).await.0, 1);
}

#[tokio::test]
async fn the_device_is_not_read_in_dwell_cooldown_or_backoff() {
    let mut dwelling = vram_policy();
    dwelling["dwell_ms"] = json!(60_000);
    let mut rig = roomy(&dwelling, good_high(), "low").await;
    assert_eq!(rig.held(0, 0).await, Hold::Dwell);
    assert_eq!(rig.readings.calls(), (0, 0));

    let mut cooling = vram_policy();
    cooling["cooldown_ms"] = json!(10_000);
    let mut rig = roomy(&cooling, good_high(), "high").await;
    let down = (0, SwitchTrigger::QueuePressure);
    assert_eq!(rig.switched(9, 0).await, down);
    assert_eq!(rig.held(0, 1_000).await, Hold::Cooldown);
    assert_eq!(rig.readings.calls(), (0, 0));
    assert_eq!(rig.held(0, 10_000).await, Hold::MemorySettling);
    assert_eq!(rig.readings.calls(), (0, 1), "cooldown over: read");

    let mut rig = roomy(&vram_policy(), failing_high(), "low").await;
    assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
    let (_, _, outcome) = rig.attempt(0, 5_000).await;
    assert!(
        matches!(outcome, SwitchOutcome::RolledBack { .. }),
        "{outcome:?}"
    );
    assert_eq!(rig.readings.calls(), (0, 2));
    assert_eq!(rig.held(0, 6_000).await, Hold::MemoryBackoff);
    assert_eq!(rig.held(0, 60_000).await, Hold::MemoryBackoff);
    assert_eq!(rig.readings.calls(), (0, 2), "backed off: not read");
}

#[tokio::test]
async fn the_device_is_read_at_most_once_per_second() {
    let mut rig = roomy(&vram_policy(), good_high(), "low").await;
    assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
    rig.readings.set_device(Some(0));
    assert_eq!(rig.held(0, 100).await, Hold::MemorySettling, "reused");
    assert_eq!(rig.held(0, 999).await, Hold::MemorySettling, "reused");
    assert_eq!(rig.readings.calls(), (0, 1));
    assert_eq!(rig.state.memory.report().device_free_bytes, Some(110));
    assert_eq!(rig.held(0, 1_100).await, Hold::DeviceMemory, "read again");
    assert_eq!(rig.readings.calls(), (0, 2));
    assert_eq!(rig.state.memory.report().device_free_bytes, Some(0));
    // A new resident instance never reuses the old instance's reading.
    replace_resident(&mut rig, "low", None).await;
    rig.readings.set_device(Some(110));
    assert_eq!(rig.held(0, 1_200).await, Hold::MemorySettling);
    assert_eq!(rig.readings.calls(), (0, 3));
}
