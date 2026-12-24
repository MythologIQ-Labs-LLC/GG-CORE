//! Negative controls for reservation provenance (#226 finding 2), with a
//! fake that keeps its `SlotAdmission` exactly as `GgufGenerator` does.
//! Forgery and replay (`Clone`) are compile-time refusals: see the
//! `compile_fail` doctests on `memory::SlotAdmission`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use super::super::super::resident_tests::{meta, setup};
use super::super::super::{LifecycleError, ModelLifecycle};
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceError, InferenceInput, InferenceOutput, Model,
};
use crate::memory::{ResidentGuard, ResourceLimits, ResourceLimitsConfig, SlotAdmission};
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
    fn prepare_slots(&self, n: usize, admission: SlotAdmission) -> Result<(), InferenceError> {
        self.prepared.store(n, Ordering::SeqCst);
        let _ = self.admission.set(admission);
        Ok(())
    }
    fn slots_admitted_by(&self, reservation: Option<&ResidentGuard>) -> bool {
        self.prepared.load(Ordering::SeqCst) == 0
            || reservation.is_some_and(|g| self.admission.get().is_some_and(|a| a.held_by(g)))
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

/// A slotted model prepared (two slots) under `limits`, with its guard.
fn prepared(limits: Option<&ResourceLimits>) -> (Arc<dyn Model>, Option<ResidentGuard>) {
    admit_and_prepare(Arc::new(Slotted::default()), limits, None, 2).expect("prepare")
}

async fn refused(lc: &ModelLifecycle, model: Arc<dyn Model>, guard: Option<ResidentGuard>) {
    let r = lc
        .load_reserved("m".into(), meta("m", 100), model, guard)
        .await;
    assert!(matches!(r, Err(LifecycleError::LoadFailed(_))), "{r:?}");
    assert!(!lc.is_loaded("m").await);
}

/// `prepare_model_with_spec(None, ..)` core: slots prepared with no limits.
#[tokio::test(flavor = "current_thread")]
async fn slots_prepared_without_limits_are_refused_under_limits() {
    let (lifecycle, limits) = setup(1_000);
    let (model, guard) = prepared(None);
    assert!(guard.is_none());
    refused(&lifecycle, model, None).await;
    let late = limits
        .reserve_resident(SIZE + 2 * SLOT)
        .expect("after the fact");
    refused(&lifecycle, prepared(None).0, Some(late)).await;
    assert_eq!(
        limits.current_memory(),
        0,
        "nothing charged after allocation"
    );
}

/// Slots reserved against other limits never satisfy this lifecycle, with
/// the foreign reservation or without it.
#[tokio::test(flavor = "current_thread")]
async fn slots_reserved_against_other_limits_are_refused() {
    let (lifecycle, limits) = setup(1_000);
    let other = other_limits();
    let (model, guard) = prepared(Some(&other));
    assert_eq!(other.current_memory(), SIZE + 2 * SLOT);
    refused(&lifecycle, model, guard).await;
    assert_eq!(
        other.current_memory(),
        0,
        "foreign charge returned with the model"
    );
    let (model, guard) = prepared(Some(&other));
    drop(guard);
    refused(&lifecycle, model, None).await;
    assert_eq!((limits.current_memory(), other.current_memory()), (0, 0));
}

/// Detachment: once the reservation that admitted the slots is dropped or
/// swapped for another in-limits guard, the admission matches nothing.
#[tokio::test(flavor = "current_thread")]
async fn a_dropped_or_swapped_reservation_detaches_the_admission() {
    let (lifecycle, limits) = setup(1_000);
    let (model, guard) = prepared(Some(&limits));
    drop(guard);
    refused(&lifecycle, model, None).await;
    let (model, guard) = prepared(Some(&limits));
    let swapped = limits.reserve_resident(SIZE + 2 * SLOT).expect("swap");
    drop(guard);
    refused(&lifecycle, model, Some(swapped)).await;
    assert_eq!(limits.current_memory(), 0);
}

/// Reuse: model A's admitted reservation cannot carry model B's slots.
#[tokio::test(flavor = "current_thread")]
async fn one_models_reservation_cannot_admit_another_models_slots() {
    let (lifecycle, limits) = setup(1_000);
    let (model_a, guard_a) = prepared(Some(&limits));
    let (model_b, guard_b) = prepared(Some(&limits));
    // B moves in as sole owner, so its refusal releases guard A at once.
    refused(&lifecycle, model_b, guard_a).await;
    drop((model_a, guard_b));
    assert_eq!(limits.current_memory(), 0);
}

/// A pre-load reservation charged to other limits is refused even for a
/// backend without prepared slots (weights would bypass this budget).
#[tokio::test(flavor = "current_thread")]
async fn a_foreign_weights_reservation_is_refused() {
    let (lifecycle, limits) = setup(1_000);
    let other = other_limits();
    let weights = Arc::new(Slotted::default());
    let foreign = other.reserve_resident(SIZE).expect("foreign");
    refused(&lifecycle, weights, Some(foreign)).await;
    assert_eq!((limits.current_memory(), other.current_memory()), (0, 0));
}

/// Positive control: the lifecycle's own limits admit and charge the pool.
#[tokio::test(flavor = "current_thread")]
async fn slots_reserved_against_the_lifecycle_limits_register() {
    let (lifecycle, limits) = setup(1_000);
    let (model, guard) = prepared(Some(&limits));
    lifecycle
        .load_reserved("m".into(), meta("m", 100), model, guard)
        .await
        .expect("admitted");
    assert_eq!(limits.current_memory(), SIZE + 2 * SLOT);
    lifecycle.unload("m").await.expect("unload");
    assert_eq!(limits.current_memory(), 0);
}

/// Identity, not limits or size: an admission matches only its own guard,
/// through a resize, and never after that guard is gone.
#[test]
fn an_admission_matches_only_its_own_live_reservation() {
    let limits = other_limits();
    let mut own = limits.reserve_resident(10).expect("own");
    let twin = limits.reserve_resident(10).expect("twin");
    let admission = SlotAdmission::reserved(&own);
    own.resize(40).expect("resize keeps identity");
    assert!(admission.held_by(&own));
    assert!(!admission.held_by(&twin));
    assert!(!SlotAdmission::unlimited().held_by(&own));
    drop(own);
    let after = limits.reserve_resident(10).expect("after");
    assert!(!admission.held_by(&after) && !admission.held_by(&twin));
}
