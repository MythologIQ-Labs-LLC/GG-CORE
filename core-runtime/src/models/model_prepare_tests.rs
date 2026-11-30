//! Load-time slot admission with a fake model (plan v4 §6, I2, I6).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use super::*;
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceError, InferenceInput, InferenceOutput,
};
use crate::memory::{ResourceLimitsConfig, SlotAdmission};

const SIZE: usize = 1_000;
const SLOT: usize = 300;

struct Slots {
    slot: Option<usize>,
    prepared: AtomicUsize,
    fail_prepare: bool,
    /// Budget charged when this model was dropped (must still include it).
    charge_at_drop: Arc<AtomicUsize>,
    limits: Option<ResourceLimits>,
    prepare_calls: AtomicUsize,
    dropped: Arc<AtomicBool>,
}

impl Drop for Slots {
    fn drop(&mut self) {
        let charged = self
            .limits
            .as_ref()
            .map_or(0, ResourceLimits::current_memory);
        self.charge_at_drop.store(charged, Ordering::SeqCst);
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Model for Slots {
    fn model_id(&self) -> &str {
        "slots"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        SIZE + self.prepared.load(Ordering::SeqCst) * self.slot.unwrap_or(0)
    }
    fn prepared_slot_bytes(&self) -> Option<usize> {
        self.slot
    }
    fn prepare_slots(&self, capacity: usize, _: &SlotAdmission) -> Result<(), InferenceError> {
        self.prepare_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_prepare {
            return Err(InferenceError::ModelError(
                "synthetic prepare failure".into(),
            ));
        }
        self.prepared.store(capacity, Ordering::SeqCst);
        Ok(())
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

fn limits(total: usize) -> ResourceLimits {
    ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: SLOT,
        max_total_memory: total,
        max_concurrent: 2,
    })
}

fn model(
    slot: Option<usize>,
    fail_prepare: bool,
    limits: Option<&ResourceLimits>,
) -> (Arc<dyn Model>, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let charge = Arc::new(AtomicUsize::new(usize::MAX));
    let dropped = Arc::new(AtomicBool::new(false));
    let m = Slots {
        slot,
        prepared: AtomicUsize::new(0),
        fail_prepare,
        charge_at_drop: Arc::clone(&charge),
        limits: limits.cloned(),
        prepare_calls: AtomicUsize::new(0),
        dropped: Arc::clone(&dropped),
    };
    (Arc::new(m), charge, dropped)
}

#[test]
fn the_whole_pool_is_reserved_before_preparing() {
    let l = limits(10_000);
    let (m, _, _) = model(Some(SLOT), false, Some(&l));
    let pre = l.reserve_resident(SIZE).expect("file-size reservation");
    let (m, guard) = admit_and_prepare(m, Some(&l), Some(pre), 2).expect("fits");
    assert_eq!(l.current_memory(), SIZE + 2 * SLOT);
    assert_eq!(m.memory_usage(), SIZE + 2 * SLOT);
    drop((m, guard));
}

#[test]
fn a_pool_that_does_not_fit_fails_the_load_and_drops_the_model_first() {
    let l = limits(SIZE + SLOT); // weights + one slot; two requested
    let (m, charge_at_drop, dropped) = model(Some(SLOT), false, Some(&l));
    let pre = l.reserve_resident(SIZE).expect("file-size reservation");
    let err = admit_and_prepare(m, Some(&l), Some(pre), 2)
        .err()
        .expect("refused");
    assert!(
        matches!(
            err,
            ModelOpError::Lifecycle(LifecycleError::ResourceExhausted(_))
        ),
        "{err:?}"
    );
    assert!(dropped.load(Ordering::SeqCst));
    assert_eq!(
        charge_at_drop.load(Ordering::SeqCst),
        SIZE,
        "model dropped while still charged"
    );
    assert_eq!(l.current_memory(), 0, "baseline after refusal");
}

#[test]
fn an_unbounded_shape_prepares_nothing_and_keeps_its_refusal() {
    let l = limits(10_000);
    let (m, _, _) = model(Some(usize::MAX), false, Some(&l));
    let (m, guard) = admit_and_prepare(m, Some(&l), None, 2).expect("loads as today");
    assert_eq!(m.memory_usage(), SIZE);
    assert_eq!(l.current_memory(), SIZE);
    drop((m, guard));
}

#[test]
fn a_slot_above_the_per_call_ceiling_prepares_nothing() {
    let l = limits(10_000);
    l.set_per_call_ceiling(SLOT - 1).expect("ceiling");
    let (m, _, _) = model(Some(SLOT), false, Some(&l));
    let (m, guard) = admit_and_prepare(m, Some(&l), None, 2).expect("loads as today");
    assert_eq!(
        m.memory_usage(),
        SIZE,
        "no context prepared above the ceiling"
    );
    let refused = l.try_acquire_working(SLOT);
    assert!(refused.is_err(), "requests keep today's ceiling refusal");
    drop((m, guard));
}

#[test]
fn a_failed_prepare_drops_the_model_before_its_reservation() {
    let l = limits(10_000);
    let (m, charge_at_drop, _) = model(Some(SLOT), true, Some(&l));
    let err = admit_and_prepare(m, Some(&l), None, 2)
        .err()
        .expect("prepare failed");
    assert!(matches!(err, ModelOpError::Backend(_)), "{err:?}");
    assert_eq!(charge_at_drop.load(Ordering::SeqCst), SIZE + 2 * SLOT);
    assert_eq!(l.current_memory(), 0);
}

#[test]
fn a_backend_without_slots_is_untouched() {
    let l = limits(10_000);
    let (m, _, _) = model(None, false, Some(&l));
    let (m, guard) = admit_and_prepare(m, Some(&l), None, 2).expect("untouched");
    assert!(
        guard.is_none(),
        "no reservation taken here for slot-less backends"
    );
    assert_eq!(m.memory_usage(), SIZE);
}

#[test]
fn pool_specs_separate_capacity_from_thread_split() {
    let l = limits(10_000);
    assert_eq!(
        PoolSpec::daemon(3),
        PoolSpec {
            capacity: 3,
            threads_split: 3
        }
    );
    assert_eq!(
        PoolSpec::embedded(Some(&l)),
        PoolSpec {
            capacity: 2,
            threads_split: 1
        }
    );
    assert_eq!(
        PoolSpec::embedded(None),
        PoolSpec {
            capacity: 1,
            threads_split: 1
        }
    );
}
