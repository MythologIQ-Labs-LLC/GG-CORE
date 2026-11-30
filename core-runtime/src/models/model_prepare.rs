//! Load-time admission of prepared execution slots (worker context reuse
//! plan v4 §6). One function for daemon and embedded loads:
//!
//! 1. the backend was dispatched **unprepared** (weights only, under the
//!    file-size reservation);
//! 2. the reservation is resized to `weights + n × slot_bytes` — the slots
//!    are reserved *before* any context is allocated (I2);
//! 3. `n` contexts are prepared; failure drops the model before its budget.
//!
//! Fail closed: the whole pool must fit or the load fails (no silent
//! degradation). `n = 0` only where requests are refused today anyway: a
//! shape that cannot be bounded (`UNBOUNDED`) or one above the operator
//! per-call ceiling (I6). Backends without slots (ONNX) are untouched.

use std::sync::Arc;

use super::lifecycle::LifecycleError;
use super::model_ops::ModelOpError;
use crate::engine::Model;
use crate::memory::{ResidentGuard, ResourceLimits, SlotAdmission};

/// How many contexts a load prepares, and how many ways its CPU threads
/// are split (separate on purpose: plan v3 C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSpec {
    pub capacity: usize,
    pub threads_split: usize,
}

impl PoolSpec {
    /// Daemon: one context per worker loop, threads split across them.
    pub fn daemon(workers: usize) -> Self {
        let workers = workers.max(1);
        Self {
            capacity: workers,
            threads_split: workers,
        }
    }

    /// Embedded (FFI/Python/façade): `max_concurrent` contexts with
    /// single-context threads (V7 contract kept; V1_EMBEDDED_CONTRACT_BASELINE).
    pub fn embedded(limits: Option<&ResourceLimits>) -> Self {
        Self {
            capacity: ResourceLimits::worker_loops(limits),
            threads_split: 1,
        }
    }
}

/// Slots to prepare for a model whose slot costs `slot` bytes.
fn slots_for(slot: usize, capacity: usize, limits: Option<&ResourceLimits>) -> usize {
    let over_ceiling = limits
        .and_then(ResourceLimits::per_call_ceiling)
        .is_some_and(|c| slot > c);
    if slot == usize::MAX || over_ceiling {
        0
    } else {
        capacity
    }
}

/// Reserve the slots, then prepare them. Takes the (sole) model so that a
/// failure can drop it *before* its reservation (#219 ordering).
pub(crate) fn admit_and_prepare(
    model: Arc<dyn Model>,
    limits: Option<&ResourceLimits>,
    guard: Option<ResidentGuard>,
    capacity: usize,
) -> Result<(Arc<dyn Model>, Option<ResidentGuard>), ModelOpError> {
    let Some(slot) = model.prepared_slot_bytes() else {
        return Ok((model, guard));
    };
    let n = slots_for(slot, capacity, limits);
    let total = n
        .checked_mul(slot)
        .and_then(|b| b.checked_add(model.memory_usage()));
    let mut guard = guard;
    let admitted = reserve(limits, &mut guard, total).map_err(ModelOpError::Lifecycle);
    let prepared = admitted.and_then(|()| {
        // Provenance: the guard that now holds the slot bytes, or none.
        let admission = guard
            .as_ref()
            .map_or_else(SlotAdmission::unlimited, SlotAdmission::reserved);
        model
            .prepare_slots(n, &admission)
            .map_err(|e| ModelOpError::Backend(e.to_string()))
    });
    if let Err(e) = prepared {
        // Contexts made so far were freed by `prepare_slots`; free the
        // weights, and only then return the budget.
        drop(model);
        drop(guard);
        return Err(e);
    }
    Ok((model, guard))
}

/// Resize the pre-load reservation in place (or take one) to `total` bytes.
/// On refusal `slot` keeps its prior reservation so the caller controls
/// drop order.
fn reserve(
    limits: Option<&ResourceLimits>,
    slot: &mut Option<ResidentGuard>,
    total: Option<usize>,
) -> Result<(), LifecycleError> {
    let exhausted = |detail: String| {
        LifecycleError::ResourceExhausted(format!(
            "{detail} (model weights plus its prepared GGUF contexts; GG_CORE_MAX_TOTAL_MEMORY bounds them)"
        ))
    };
    let Some(total) = total else {
        return Err(exhausted("prepared context bytes overflow".into()));
    };
    match (limits, slot.as_mut()) {
        (_, Some(guard)) => guard.resize(total).map_err(|e| exhausted(e.to_string())),
        (Some(limits), None) => {
            *slot = Some(
                limits
                    .reserve_resident(total)
                    .map_err(|e| exhausted(e.to_string()))?,
            );
            Ok(())
        }
        (None, None) => Ok(()),
    }
}

/// Private RAII owner for a prepared model's preflight reservation.
/// This Arc clone prevents the public `PreparedModel.model` field from running
/// its native destructor before we can transfer the guard into the same
/// fail-closed resident release boundary used by the lifecycle (#219).
pub(super) struct PreparedReservation {
    model: Option<Arc<dyn Model>>,
    guard: Option<crate::memory::ResidentGuard>,
}

impl PreparedReservation {
    pub(super) fn new(model: &Arc<dyn Model>, guard: crate::memory::ResidentGuard) -> Self {
        Self {
            model: Some(Arc::clone(model)),
            guard: Some(guard),
        }
    }

    pub(super) fn into_guard(mut self) -> crate::memory::ResidentGuard {
        let guard = self.guard.take().expect("prepared reservation present");
        // The public PreparedModel model is still alive, so dropping the
        // extra ownership here never destroys the backend before register.
        drop(self.model.take());
        guard
    }
}

impl Drop for PreparedReservation {
    fn drop(&mut self) {
        if let (Some(model), Some(guard)) = (self.model.take(), self.guard.take()) {
            super::lifecycle::release_prepared_reservation(model, guard);
        }
    }
}

#[cfg(test)]
#[path = "model_prepare_tests.rs"]
mod tests;
