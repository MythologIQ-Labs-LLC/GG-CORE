//! Adaptive memory gates over the real lifecycle and coordinator with the
//! fake preparer and an injected readings source (model-free). Footprints:
//! low 110 B, high 310 B; a step up to high needs 410 B of host memory.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::adaptive_tests::{make_rig_with, two_tiers, Rig, HIGH, LOW};
use super::support::*;
use super::*;
use crate::models::adaptive_controller::{Hold, SwitchTrigger};
use crate::models::adaptive_executor::readings::SharedReadings;
use crate::models::adaptive_executor::{adaptive_step, ExecutorState, StepOutcome};
use crate::models::adaptive_test_fixtures::memory::FakeReadings;
use crate::models::adaptive_test_fixtures::{binding, with_host_memory, with_vram};
use crate::models::evidence_test_fixtures::{fill, RecordSpec};

pub(super) struct MemoryRig {
    pub(super) rig: Rig,
    pub(super) readings: Arc<FakeReadings>,
    pub(super) start: Instant,
    pub(super) state: ExecutorState,
}

pub(super) fn host_policy() -> Value {
    with_host_memory(two_tiers())
}

pub(super) fn good_high() -> Target {
    target(500, &fill('2'))
}

/// A rig with `resident` ("low" or "high") loaded, 99 resolved GPU layers
/// and a fake readings source reporting `host` (device unknown).
pub(super) async fn memory_rig(
    policy: &Value,
    high: Target,
    resident: &str,
    host: u64,
) -> MemoryRig {
    let mut high_record = RecordSpec::new('5', 9_000, 400);
    high_record.resident_bytes = 300;
    let records = [RecordSpec::new('a', 6_000, 100), high_record];
    let sets = vec![Some(binding('a')), Some(binding('5'))];
    let mut rig = make_rig_with(policy, high, &records, sets);
    let readings = FakeReadings::new(Some(host), None);
    let shared: SharedReadings = readings.clone();
    rig.ctx.readings = shared;
    rig.ctx.gpu_layers = Some(99);
    let path = if resident == "low" { LOW } else { HIGH };
    operator_load(&rig.lc, &rig.fake, path, resident).await;
    let start = Instant::now();
    MemoryRig {
        rig,
        readings,
        start,
        state: ExecutorState::new(start),
    }
}

impl MemoryRig {
    /// One evaluation at queue `depth`, `ms` after the rig's start.
    pub(super) async fn step(&mut self, depth: usize, ms: u64) -> StepOutcome {
        let at = self.start + Duration::from_millis(ms);
        adaptive_step(&self.rig.ctx, &mut self.state, depth, at).await
    }

    pub(super) async fn held(&mut self, depth: usize, ms: u64) -> Hold {
        match self.step(depth, ms).await {
            StepOutcome::Held(hold) => hold,
            other => panic!("expected a hold at {ms} ms, got {other:?}"),
        }
    }

    /// An attempt at `ms`: its target tier, trigger and outcome. The fake's
    /// holds are dropped so a later switch can drain.
    pub(super) async fn attempt(
        &mut self,
        depth: usize,
        ms: u64,
    ) -> (usize, SwitchTrigger, SwitchOutcome) {
        let StepOutcome::Attempted {
            to_tier,
            outcome,
            trigger,
        } = self.step(depth, ms).await
        else {
            panic!("expected an attempt at {ms} ms")
        };
        self.rig.fake.release(LOW);
        self.rig.fake.release(HIGH);
        (to_tier, trigger, outcome)
    }

    /// [`Self::attempt`] that must have switched.
    pub(super) async fn switched(&mut self, depth: usize, ms: u64) -> (usize, SwitchTrigger) {
        let (to_tier, trigger, outcome) = self.attempt(depth, ms).await;
        assert!(
            matches!(outcome, SwitchOutcome::Switched { .. }),
            "{outcome:?}"
        );
        (to_tier, trigger)
    }
}

#[tokio::test]
async fn a_legacy_policy_never_calls_the_readings_source() {
    let mut rig = memory_rig(&two_tiers(), good_high(), "low", 0).await;
    assert_eq!(rig.switched(0, 0).await, (1, SwitchTrigger::QueueIdle));
    assert_eq!(rig.switched(9, 1).await, (0, SwitchTrigger::QueuePressure));
    assert_eq!(rig.held(2, 2).await, Hold::Steady);
    assert_eq!(rig.readings.calls(), (0, 0));
}

#[tokio::test]
async fn the_device_is_read_only_for_the_vram_gate_at_the_measured_layers() {
    let mut host_only = memory_rig(&host_policy(), good_high(), "low", 410).await;
    host_only.step(0, 0).await;
    host_only.step(0, 1).await;
    assert_eq!(host_only.readings.calls(), (2, 0));
    let vram = with_vram(two_tiers());
    for (layers, device_reads, hold) in [
        (None, 0, Hold::DeviceMemoryUnknown),
        (Some(98), 0, Hold::DeviceMemoryUnknown),
        (Some(99), 1, Hold::DeviceMemoryUnknown),
    ] {
        let mut rig = memory_rig(&vram, good_high(), "low", 0).await;
        rig.rig.ctx.gpu_layers = layers;
        assert_eq!(rig.held(0, 0).await, hold, "{layers:?}");
        assert_eq!(rig.readings.calls(), (0, device_reads), "{layers:?}");
    }
    let mut top = memory_rig(&vram, good_high(), "high", 0).await;
    assert_eq!(top.held(0, 0).await, Hold::AtTopTier);
    assert_eq!(top.readings.calls(), (0, 0), "no step-up target");
    let mut fits = memory_rig(&vram, good_high(), "low", 0).await;
    fits.readings.set_device(Some(110));
    assert_eq!(fits.held(0, 0).await, Hold::MemorySettling);
    assert_eq!(fits.switched(0, 5_000).await.0, 1);
}

#[tokio::test]
async fn one_passing_sample_does_not_step_up_and_a_sustained_room_does() {
    let mut rig = memory_rig(&host_policy(), good_high(), "low", 410).await;
    assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
    assert_eq!(rig.held(0, 4_999).await, Hold::MemorySettling);
    assert_eq!(rig.switched(0, 5_000).await, (1, SwitchTrigger::QueueIdle));
    let mut short = memory_rig(&host_policy(), good_high(), "low", 409).await;
    assert_eq!(short.held(0, 0).await, Hold::HostMemory);
    assert_eq!(short.held(0, 60_000).await, Hold::HostMemory);
}

#[tokio::test]
async fn a_failing_or_unknown_sample_restarts_the_room_streak() {
    for (bad, hold) in [
        (Some(409), Hold::HostMemory),
        (None, Hold::HostMemoryUnknown),
    ] {
        let mut rig = memory_rig(&host_policy(), good_high(), "low", 410).await;
        assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
        rig.readings.set_host(bad);
        assert_eq!(rig.held(0, 3_000).await, hold);
        rig.readings.set_host(Some(410));
        assert_eq!(rig.held(0, 6_000).await, Hold::MemorySettling);
        assert_eq!(rig.held(0, 10_999).await, Hold::MemorySettling);
        assert_eq!(rig.switched(0, 11_000).await.0, 1);
    }
}

/// Unload and reload `id` (a new instance); with `gap_at`, one evaluation
/// in between sees no resident tier.
async fn replace_resident(rig: &mut MemoryRig, id: &str, gap_at: Option<u64>) {
    rig.rig.lc.unload(id).await.expect("unload");
    if let Some(ms) = gap_at {
        assert_eq!(rig.held(0, ms).await, Hold::NoResidentTier);
    }
    let path = if id == "low" { LOW } else { HIGH };
    operator_load(&rig.rig.lc, &rig.rig.fake, path, id).await;
}

#[tokio::test]
async fn a_resident_change_or_a_gap_restarts_the_room_timer() {
    for gap in [None, Some(1_000)] {
        let mut rig = memory_rig(&host_policy(), good_high(), "low", 410).await;
        assert_eq!(rig.held(0, 0).await, Hold::MemorySettling);
        replace_resident(&mut rig, "low", gap).await;
        assert_eq!(rig.held(0, 5_000).await, Hold::MemorySettling, "{gap:?}");
        assert_eq!(rig.held(0, 9_999).await, Hold::MemorySettling);
        assert_eq!(rig.switched(0, 10_000).await.0, 1);
    }
}

#[tokio::test]
async fn a_resident_change_or_a_gap_restarts_the_low_timer() {
    for gap in [None, Some(3_500)] {
        let mut rig = memory_rig(&host_policy(), good_high(), "high", 10).await;
        assert_eq!(rig.held(0, 0).await, Hold::AtTopTier);
        assert_eq!(rig.held(0, 3_000).await, Hold::AtTopTier);
        assert_eq!(rig.state.memory.report().memory_low_ms, Some(3_000));
        replace_resident(&mut rig, "high", gap).await;
        if gap.is_some() {
            assert_eq!(rig.state.memory.report().memory_low_ms, None);
        }
        assert_eq!(rig.held(0, 6_000).await, Hold::AtTopTier, "{gap:?}");
        assert_eq!(rig.state.memory.report().memory_low_ms, Some(0));
        let down = (0, SwitchTrigger::HostMemoryLow);
        assert_eq!(rig.switched(0, 11_000).await, down);
    }
}

#[path = "adaptive_executor_low_tests.rs"]
mod low_tests;

#[path = "adaptive_executor_queue_tests.rs"]
mod queue_tests;

#[path = "adaptive_executor_probe_tests.rs"]
mod probe_tests;
