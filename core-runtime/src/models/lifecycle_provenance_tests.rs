//! Negative controls for reservation provenance (#226 finding 2), with a
//! fake that keeps its `SlotAdmission` exactly as `GgufGenerator` does.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use super::super::super::resident_tests::{meta, setup};
use super::super::super::LifecycleError;
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceError, InferenceInput, InferenceOutput, Model,
};
use crate::memory::{ResourceLimits, ResourceLimitsConfig, SlotAdmission};
use crate::models::admit_and_prepare;

const SIZE: usize = 100;
const SLOT: usize = 30;

#[derive(Default)]
struct Slotted {
    prepared: AtomicUsize,
    admission: OnceLock<SlotAdmission>,
}

#[async_trait::async_trait]
impl Model for Slotted {
    fn model_id(&self) -> &str {
        "slotted"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        SIZE + self.prepared.load(Ordering::SeqCst) * SLOT
    }
    fn prepared_slot_bytes(&self) -> Option<usize> {
        Some(SLOT)
    }
    fn prepare_slots(&self, n: usize, admission: &SlotAdmission) -> Result<(), InferenceError> {
        self.prepared.store(n, Ordering::SeqCst);
        let _ = self.admission.set(admission.clone());
        Ok(())
    }
    fn slots_admitted_under(&self, limits: &ResourceLimits) -> bool {
        self.prepared.load(Ordering::SeqCst) == 0
            || self
                .admission
                .get()
                .is_some_and(|a| a.admitted_under(limits))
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

fn other_limits() -> ResourceLimits {
    ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 10,
        max_total_memory: 10_000,
        max_concurrent: 2,
    })
}

fn slotted() -> Arc<dyn Model> {
    Arc::new(Slotted::default())
}

fn assert_refused<T: std::fmt::Debug>(r: Result<T, LifecycleError>) {
    assert!(matches!(r, Err(LifecycleError::LoadFailed(_))), "{r:?}");
}

/// `prepare_model_with_spec(None, ..)` core: slots prepared with no limits.
#[tokio::test(flavor = "current_thread")]
async fn slots_prepared_without_limits_are_refused_under_limits() {
    let (lifecycle, limits) = setup(1_000);
    let (model, guard) = admit_and_prepare(slotted(), None, None, 2).expect("unlimited prepare");
    assert!(guard.is_none());
    assert_refused(
        lifecycle
            .load_reserved("m".into(), meta("m", 100), model, None)
            .await,
    );
    assert_eq!(limits.current_memory(), 0, "nothing charged after the fact");
    assert!(!lifecycle.is_loaded("m").await);
}

/// Slots reserved against other limits never satisfy this lifecycle, with
/// or without that foreign reservation passed in.
#[tokio::test(flavor = "current_thread")]
async fn slots_reserved_against_other_limits_are_refused() {
    let (lifecycle, limits) = setup(1_000);
    let other = other_limits();
    let (model, guard) = admit_and_prepare(slotted(), Some(&other), None, 2).expect("prepare");
    assert_eq!(other.current_memory(), SIZE + 2 * SLOT);
    assert_refused(
        lifecycle
            .load_reserved("m".into(), meta("m", 100), model, guard)
            .await,
    );
    assert_eq!(
        other.current_memory(),
        0,
        "foreign reservation returned with the model"
    );
    let (model, guard) = admit_and_prepare(slotted(), Some(&other), None, 2).expect("prepare");
    drop(guard); // the foreign charge is gone; the admission still names `other`
    assert_refused(
        lifecycle
            .load_reserved("m".into(), meta("m", 100), model, None)
            .await,
    );
    assert_eq!((limits.current_memory(), other.current_memory()), (0, 0));
}

/// A pre-load reservation charged to other limits is refused even for a
/// backend without prepared slots (weights would bypass this budget).
#[tokio::test(flavor = "current_thread")]
async fn a_foreign_weights_reservation_is_refused() {
    let (lifecycle, limits) = setup(1_000);
    let other = other_limits();
    let (model, _) = admit_and_prepare(slotted(), Some(&other), None, 0).expect("no slots");
    let foreign = other.reserve_resident(SIZE).expect("foreign");
    assert_refused(
        lifecycle
            .load_reserved("m".into(), meta("m", 100), model, Some(foreign))
            .await,
    );
    assert_eq!((limits.current_memory(), other.current_memory()), (0, 0));
}

/// Positive control: the lifecycle's own limits admit and charge the pool.
#[tokio::test(flavor = "current_thread")]
async fn slots_reserved_against_the_lifecycle_limits_register() {
    let (lifecycle, limits) = setup(1_000);
    let (model, guard) = admit_and_prepare(slotted(), Some(&limits), None, 2).expect("prepare");
    lifecycle
        .load_reserved("m".into(), meta("m", 100), model, guard)
        .await
        .expect("admitted");
    assert_eq!(limits.current_memory(), SIZE + 2 * SLOT);
    lifecycle.unload("m").await.expect("unload");
    assert_eq!(limits.current_memory(), 0);
}

/// An admission outlives nothing: once its limits are gone it matches none.
#[test]
fn an_admission_never_matches_other_or_dropped_limits() {
    let a = other_limits();
    let guard = a.reserve_resident(1).expect("reserve");
    let admission = SlotAdmission::reserved(&guard);
    assert!(admission.admitted_under(&a) && admission.admitted_under(&a.clone()));
    assert!(!admission.admitted_under(&other_limits()));
    assert!(!SlotAdmission::unlimited().admitted_under(&a));
    drop((guard, a));
    assert!(!admission.admitted_under(&other_limits()));
}
