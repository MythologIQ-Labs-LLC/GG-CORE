//! The stated limit (plan C5) with a real `RequestQueue` and resource
//! limits: a switch needs the scheduler barrier and zero in-flight work.
//! A blocked memory step down is never deferred; a blocked queue-pressure
//! step down still is. Also: a held GPU gate never blocks an evaluation.

use std::sync::mpsc;
use std::time::Duration;

use super::super::adaptive_tests::two_tiers;
use super::super::*;
use super::{good_high, host_policy, memory_rig, MemoryRig};
use crate::engine::gpu_admission::lock_gpu_allocation;
use crate::models::adaptive_controller::{AdaptiveSignals, Hold, MemoryInputs, SwitchTrigger};
use crate::models::adaptive_executor::readings::host_readings;
use crate::models::adaptive_executor::{adaptive_step_signals_at, StepOutcome};
use crate::models::adaptive_test_fixtures::with_vram;
use crate::scheduler::{RequestQueue, RequestQueueConfig};

/// One evaluation through `queue` at matching depth `depth`.
async fn queued(rig: &mut MemoryRig, queue: &RequestQueue, depth: usize, ms: u64) -> StepOutcome {
    let signals = AdaptiveSignals {
        now: rig.start + Duration::from_millis(ms),
        queue_depth: depth,
        oldest_wait_ms: 0,
        other_pending: 0,
        active_work: 0,
        memory: MemoryInputs::default(),
    };
    adaptive_step_signals_at(&rig.rig.ctx, &mut rig.state, signals, Some(queue)).await
}

fn hold(outcome: StepOutcome) -> Hold {
    match outcome {
        StepOutcome::Held(hold) => hold,
        other => panic!("expected a hold, got {other:?}"),
    }
}

#[tokio::test]
async fn a_blocked_memory_step_down_is_not_deferred_and_recovery_cancels_it() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10).await;
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let in_flight = rig.rig.limits.try_acquire(1).expect("in-flight work");
    assert_eq!(hold(queued(&mut rig, &queue, 0, 0).await), Hold::AtTopTier);
    let blocked = hold(queued(&mut rig, &queue, 0, 5_000).await);
    assert_eq!(blocked, Hold::PendingPinnedWork);
    assert!(
        rig.rig.lc.is_loaded("high").await,
        "no step down under work"
    );
    // Still low and still blocked: re-evaluated from the live streak.
    let again = hold(queued(&mut rig, &queue, 0, 6_000).await);
    assert_eq!(again, Hold::PendingPinnedWork);
    rig.readings.set_host(Some(10_000));
    drop(in_flight);
    let recovered = hold(queued(&mut rig, &queue, 0, 7_000).await);
    assert_eq!(recovered, Hold::AtTopTier, "nothing was deferred");
    assert!(rig.rig.lc.is_loaded("high").await);
}

#[tokio::test]
async fn an_unblocked_memory_step_down_fires_through_the_queue() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10).await;
    let queue = RequestQueue::new(RequestQueueConfig::default());
    assert_eq!(hold(queued(&mut rig, &queue, 0, 0).await), Hold::AtTopTier);
    let outcome = queued(&mut rig, &queue, 0, 5_000).await;
    assert!(
        matches!(
            outcome,
            StepOutcome::Attempted {
                to_tier: 0,
                trigger: SwitchTrigger::HostMemoryLow,
                outcome: SwitchOutcome::Switched { .. },
            }
        ),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_blocked_queue_downshift_still_defers_and_reports_queue_pressure() {
    let mut rig = memory_rig(&host_policy(), good_high(), "high", 10_000).await;
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let in_flight = rig.rig.limits.try_acquire(1).expect("in-flight work");
    let blocked = hold(queued(&mut rig, &queue, 9, 0).await);
    assert_eq!(blocked, Hold::PendingPinnedWork);
    drop(in_flight);
    let outcome = queued(&mut rig, &queue, 0, 1_000).await;
    assert!(
        matches!(
            outcome,
            StepOutcome::Attempted {
                to_tier: 0,
                trigger: SwitchTrigger::QueuePressure,
                outcome: SwitchOutcome::Switched { .. },
            }
        ),
        "{outcome:?}"
    );
}

/// The production readings with the allocation gate held by another
/// thread: the evaluation returns the unknown hold; a blocking lock would
/// never return.
#[tokio::test]
async fn a_held_gpu_gate_reads_unknown_without_blocking_the_step() {
    let mut rig = memory_rig(&with_vram(two_tiers()), good_high(), "low", 10_000).await;
    rig.rig.ctx.readings = host_readings();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _gate = lock_gpu_allocation().expect("gate");
        ready_tx.send(()).expect("ready");
        let _ = release_rx.recv();
    });
    ready_rx.recv().expect("gate held");
    let outcome = rig.step(0, 0).await;
    release_tx.send(()).expect("release");
    holder.join().expect("holder");
    assert_eq!(hold(outcome), Hold::DeviceMemoryUnknown);
}
