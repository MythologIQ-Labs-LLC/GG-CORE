//! Resident-budget bookkeeping for `ModelLifecycle` (Section 4 Razor sidecar).
//!
//! Every loaded model is held by a [`Resident`]: the lifecycle's own `Arc` to
//! the model plus its [`ResidentGuard`] (absent when no limits are set). On
//! unload the budget is returned only when the model's memory can actually be
//! freed: if an in-flight request still holds the model, release is deferred
//! until that request drops its handle, so a following load can never be
//! admitted against bytes that are still allocated.
//!
//! "Released" means: the last `Arc<dyn Model>` was dropped (backend
//! destructors ran) and then the guard returned the budget. It is *not* a
//! claim that the OS reclaimed every page (see llama-cpp-rs#1194).

use std::sync::Arc;

use tokio::sync::watch;

use super::LifecycleError;
use crate::engine::Model;
use crate::memory::{ResidentGuard, ResourceLimits};

#[path = "lifecycle_resident_blocking.rs"]
mod blocking;
#[path = "lifecycle_provenance.rs"]
mod provenance;
#[path = "lifecycle_resident_watch.rs"]
mod release_watch;
#[path = "lifecycle_resident_supervisor.rs"]
mod supervisor;
pub(super) use release_watch::{release_channel, ReleaseWatch};
use supervisor::enqueue_release;

/// A registered model's budget: the lifecycle's model handle and its guard.
/// Drop must explicitly release model memory before returning resident
/// budget. Field declaration order alone is unsafe if a model destructor
/// panics: Rust still drops remaining fields during unwinding (#219).
/// `done` is signalled only at the end of a completed drop, on whichever
/// thread performs it (plan v4 condition 1).
pub(super) struct Resident {
    model: Option<Arc<dyn Model>>,
    guard: Option<ResidentGuard>,
    done: Option<watch::Sender<bool>>,
}

impl Drop for Resident {
    fn drop(&mut self) {
        let (model, guard, done) = (self.model.take(), self.guard.take(), self.done.take());
        let shared = model.as_ref().is_some_and(|m| Arc::strong_count(m) > 1);

        // The lifecycle can be dropped without explicitly unloading a model.
        // Its final ownership can disappear while a native worker still holds
        // an Arc. Transfer that resident reservation to the same independent
        // supervisor rather than credit capacity early (#219).
        if guard.is_some() && shared {
            enqueue_release(Self { model, guard, done });
            return;
        }
        // A final drop that may block (joining a context refill) never runs
        // on the caller: not an executor, not the shared supervisor (K2).
        if !shared && model.as_ref().is_some_and(|m| m.release_may_block()) {
            blocking::drop_elsewhere(model, guard, done);
            return;
        }
        finish_drop(model, guard, done);
    }
}

/// Free the model, then the budget, then signal; retain fail-closed on panic.
pub(super) fn finish_drop(
    model: Option<Arc<dyn Model>>,
    guard: Option<ResidentGuard>,
    done: Option<watch::Sender<bool>>,
) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(model))) {
        Ok(()) => {
            drop(guard);
            if let Some(done) = done {
                let _ = done.send(true);
            }
        }
        Err(panic) => {
            // Backend destruction did not complete. Never credit its
            // resident memory, even if the unwind drops this Resident.
            std::mem::forget(guard);
            tracing::error!(
                target: "gg_core::lifecycle",
                "backend destructor panicked; resident capacity held fail-closed"
            );
            if !std::thread::panicking() {
                std::panic::resume_unwind(panic);
            }
            // Already unwinding: do not trigger a double-panic abort.
        }
    }
}

struct PendingRelease {
    resident: Option<Resident>,
}

impl PendingRelease {
    fn ready(&self) -> bool {
        self.resident
            .as_ref()
            .is_some_and(|resident| resident.only_owner())
    }

    fn finish(mut self) {
        if let Some(resident) = self.resident.take() {
            // A native model destructor can panic. Keep the supervisor alive
            // so other models still drain. The Resident signals its own
            // `done` only after a completed drop, never a false release.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(resident))).is_err() {
                tracing::error!(
                    target: "gg_core::lifecycle",
                    "model destructor panicked; resident capacity held fail-closed"
                );
            }
        }
    }
}

impl Drop for PendingRelease {
    fn drop(&mut self) {
        let Some(resident) = self.resident.take() else {
            return;
        };
        // Channel failure or supervisor teardown must never allow a native
        // destructor panic to unwind through an unrelated release path.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if !resident.only_owner() {
                resident.retain_budget();
            } else {
                drop(resident);
            }
        }));
        if outcome.is_err() {
            tracing::error!(
                target: "gg_core::lifecycle",
                "fallback release panicked; resident capacity held fail-closed"
            );
        }
    }
}

/// Charge `memory` resident bytes into `slot`: re-size a pre-load
/// reservation in place, or take a fresh one. On refusal `slot` keeps its
/// prior reservation so the caller controls drop order. `None` limits and
/// no reservation means unaccounted (embedded/test use).
pub(super) fn admit(
    limits: Option<&ResourceLimits>,
    slot: &mut Option<ResidentGuard>,
    memory: usize,
) -> Result<(), LifecycleError> {
    let exhausted =
        |e: crate::engine::InferenceError| LifecycleError::ResourceExhausted(e.to_string());
    match (limits, slot.as_mut()) {
        (_, Some(guard)) => guard.resize(memory).map_err(exhausted),
        (Some(limits), None) => {
            *slot = Some(limits.reserve_resident(memory).map_err(exhausted)?);
            Ok(())
        }
        (None, None) => Ok(()),
    }
}

impl Resident {
    pub(super) fn new(model: Arc<dyn Model>, guard: Option<ResidentGuard>) -> Self {
        Self {
            model: Some(model),
            guard,
            done: None,
        }
    }

    /// Access the resident's backend while retaining the reservation under
    /// the same RAII owner across every async suspension during registration.
    pub(super) fn memory_usage(&self) -> usize {
        self.model
            .as_ref()
            .expect("resident model present")
            .memory_usage()
    }

    /// Budget bytes charged by this resident (0 when unlimited).
    pub(super) fn charged_bytes(&self) -> usize {
        self.guard.as_ref().map_or(0, ResidentGuard::bytes)
    }

    /// Reservation provenance under `limits` (see `lifecycle_provenance.rs`).
    pub(super) fn provenance(&self, limits: Option<&ResourceLimits>) -> Result<(), LifecycleError> {
        provenance::check(limits, self.model.as_deref(), self.guard.as_ref())
    }

    /// Compare borrowed objects without creating a lease.
    pub(super) fn matches_model(&self, model: &dyn Model) -> bool {
        self.model
            .as_deref()
            .is_some_and(|resident| std::ptr::addr_eq(resident, model))
    }

    pub(super) fn clone_model(&self) -> Arc<dyn Model> {
        Arc::clone(self.model.as_ref().expect("resident model present"))
    }

    pub(super) fn reservation_mut(&mut self) -> &mut Option<ResidentGuard> {
        &mut self.guard
    }

    fn only_owner(&self) -> bool {
        Arc::strong_count(self.model.as_ref().expect("resident model present")) == 1
    }

    fn retain_budget(mut self) {
        // This failure path may drop its model reference while others still
        // exist, but never credits a budget whose backend is still alive,
        // and never signals a release that did not happen.
        std::mem::forget(self.guard.take());
        drop(self.done.take());
    }

    /// Return the budget once no request holds the model any more, then
    /// signal `done`. Must be called after the engine dropped its own
    /// reference.
    pub(super) fn release(mut self, done: watch::Sender<bool>) {
        self.done = Some(done);
        if self.only_owner() {
            drop(self); // model freed, budget released, then `done` (Drop)
            return;
        }
        // The supervisor holds this entire Resident independently of an
        // aborted waiter or dropped Tokio runtime.
        enqueue_release(self);
    }
}

#[cfg(test)]
#[path = "lifecycle_resident_drop_tests.rs"]
mod drop_tests;
