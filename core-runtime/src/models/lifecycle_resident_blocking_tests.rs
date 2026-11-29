//! A final drop that may block never runs on the caller (plan v4 K2) and
//! `done` is signalled only after a completed drop (condition 1).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::super::resident_tests::{meta, setup};
use super::super::super::LifecycleError;
use super::test_hooks::fail_next_spawn;
use super::BLOCKING_RELEASE_THREAD;
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceError, InferenceInput, InferenceOutput, Model,
};

/// Tests that touch the process-wide spawn-failure hook run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

const SLOW: Duration = Duration::from_millis(800);
const QUICK: Duration = Duration::from_millis(100);

struct SlowDrop {
    size: usize,
    finished: Arc<AtomicBool>,
    on_blocking_thread: Arc<AtomicBool>,
}

impl Drop for SlowDrop {
    fn drop(&mut self) {
        let here = std::thread::current().name() == Some(BLOCKING_RELEASE_THREAD);
        self.on_blocking_thread.store(here, Ordering::SeqCst);
        std::thread::sleep(SLOW);
        self.finished.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Model for SlowDrop {
    fn model_id(&self) -> &str {
        "slow"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        self.size
    }
    fn release_may_block(&self) -> bool {
        true
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        Err(InferenceError::ModelError("unused".into()))
    }
    async fn unload(&mut self) -> Result<(), InferenceError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

struct Probe {
    finished: Arc<AtomicBool>,
    elsewhere: Arc<AtomicBool>,
}

fn slow(size: usize) -> (Arc<dyn Model>, Probe) {
    let (finished, elsewhere) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let m = SlowDrop {
        size,
        finished: Arc::clone(&finished),
        on_blocking_thread: Arc::clone(&elsewhere),
    };
    (
        Arc::new(m),
        Probe {
            finished,
            elsewhere,
        },
    )
}

async fn eventually(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "condition not reached"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn unload_returns_at_once_and_signals_only_after_the_drop() {
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let (lifecycle, limits) = setup(1_000);
    let (model, probe) = slow(400);
    lifecycle
        .load("slow".into(), meta("slow", 400), model)
        .await
        .expect("fits");
    let start = Instant::now();
    lifecycle.unload("slow").await.expect("unload");
    assert!(
        start.elapsed() < QUICK,
        "unload blocked the executor: {:?}",
        start.elapsed()
    );
    let (released, _) = lifecycle.wait_released("slow", Duration::ZERO).await;
    assert!(!released, "release signalled before the model was freed");
    assert_eq!(
        limits.current_memory(),
        400,
        "budget credited before the drop"
    );
    let (released, pending) = lifecycle
        .wait_released("slow", Duration::from_secs(10))
        .await;
    assert!(released && pending == 0);
    assert!(probe.finished.load(Ordering::SeqCst) && probe.elsewhere.load(Ordering::SeqCst));
    assert_eq!(limits.current_memory(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_registration_drops_off_the_executor() {
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let (lifecycle, limits) = setup(1_000);
    let (first, _) = slow(100);
    lifecycle
        .load("dup".into(), meta("dup", 100), first)
        .await
        .expect("fits");
    let (second, probe) = slow(100);
    let start = Instant::now();
    let refused = lifecycle.load("dup".into(), meta("dup", 100), second).await;
    assert!(
        matches!(refused, Err(LifecycleError::AlreadyLoaded(_))),
        "{refused:?}"
    );
    assert!(start.elapsed() < QUICK, "{:?}", start.elapsed());
    eventually(|| probe.finished.load(Ordering::SeqCst)).await;
    assert!(probe.elsewhere.load(Ordering::SeqCst));
    eventually(|| limits.current_memory() == 100).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_supervised_release_does_not_delay_another_models_release() {
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let (lifecycle, limits) = setup(1_000);
    let (model, probe) = slow(300);
    lifecycle
        .load("held".into(), meta("held", 300), Arc::clone(&model))
        .await
        .expect("fits");
    lifecycle
        .unload("held")
        .await
        .expect("unload while an external holder exists");
    drop(model); // the supervisor now finds it releasable
    eventually(|| probe.elsewhere.load(Ordering::SeqCst)).await;
    // The supervisor handed the slow drop away and is free for the next one.
    let quick = Arc::new(super::super::super::resident_tests::Weights(50));
    lifecycle
        .load("quick".into(), meta("quick", 50), quick)
        .await
        .expect("fits");
    let start = Instant::now();
    lifecycle.unload("quick").await.expect("unload");
    let (released, _) = lifecycle
        .wait_released("quick", Duration::from_secs(5))
        .await;
    assert!(
        released && start.elapsed() < Duration::from_millis(400),
        "{:?}",
        start.elapsed()
    );
    let (released, _) = lifecycle
        .wait_released("held", Duration::from_secs(10))
        .await;
    assert!(released);
    assert_eq!(limits.current_memory(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_spawn_retains_model_and_budget_without_dropping_on_the_caller() {
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let (lifecycle, limits) = setup(1_000);
    let (model, probe) = slow(200);
    lifecycle
        .load("leak".into(), meta("leak", 200), model)
        .await
        .expect("fits");
    fail_next_spawn();
    let start = Instant::now();
    lifecycle.unload("leak").await.expect("unload");
    assert!(
        start.elapsed() < QUICK,
        "dropped on the caller: {:?}",
        start.elapsed()
    );
    let (released, _) = lifecycle
        .wait_released("leak", Duration::from_millis(300))
        .await;
    assert!(!released, "a release that never happened was signalled");
    assert!(
        !probe.finished.load(Ordering::SeqCst),
        "the model was dropped"
    );
    assert_eq!(limits.current_memory(), 200, "budget credited fail-open");
}
