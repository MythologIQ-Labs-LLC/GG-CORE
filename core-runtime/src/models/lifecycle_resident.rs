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

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::supervisor::enqueue_release;
use super::LifecycleError;
use crate::engine::Model;
use crate::memory::{ResidentGuard, ResourceLimits};

/// Resident budgets intentionally never credited because native destruction
/// did not complete or could not be supervised (#219). Process-wide.
static RETAINED_FAILURES: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// Per-thread retention count, so parallel tests observe only their own.
    static THREAD_RETAINED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Resident budgets retained fail-closed on the calling thread (tests only).
#[cfg(test)]
pub(super) fn retained_release_failures() -> u64 {
    THREAD_RETAINED.with(std::cell::Cell::get)
}

/// Every fail-closed budget retention is counted and logged, never silent.
fn record_retained(reason: &'static str) {
    RETAINED_FAILURES.fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    THREAD_RETAINED.with(|count| count.set(count.get() + 1));
    tracing::error!(
        target: "gg_core::lifecycle",
        reason,
        "resident capacity retained fail-closed"
    );
}

/// A registered model's budget: the lifecycle's model handle and its guard.
/// Drop must explicitly release model memory before returning resident
/// budget. Field declaration order alone is unsafe if a model destructor
/// panics: Rust still drops remaining fields during unwinding (#219).
pub(super) struct Resident {
    model: Option<Arc<dyn Model>>,
    guard: Option<ResidentGuard>,
}

impl Drop for Resident {
    fn drop(&mut self) {
        let model = self.model.take();
        let guard = self.guard.take();

        // The lifecycle can be dropped without explicitly unloading a model.
        // Its final ownership can disappear while a native worker still holds
        // an Arc. Transfer that resident reservation to the same independent
        // supervisor rather than credit capacity early (#219).
        if guard.is_some()
            && model
                .as_ref()
                .is_some_and(|model| Arc::strong_count(model) > 1)
        {
            let (done, _unused_watch) = release_channel();
            enqueue_release(Self { model, guard }, done);
            return;
        }

        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(model))) {
            Ok(()) => drop(guard),
            Err(panic) => {
                // Backend destruction did not complete. Never credit its
                // resident memory, even if the unwind drops this Resident.
                if guard.is_some() {
                    record_retained("model destructor panicked");
                } else {
                    tracing::error!(
                        target: "gg_core::lifecycle",
                        "model destructor panicked (unaccounted lifecycle)"
                    );
                }
                std::mem::forget(guard);
                if !std::thread::panicking() {
                    std::panic::resume_unwind(panic);
                }
                // Already unwinding: do not trigger a double-panic abort.
            }
        }
    }
}

/// Observes whether an unloaded instance has been released. A watch whose
/// sender was dropped without signalling (for example a native destructor
/// panic or unrecoverable supervisor failure) reads as *not* released.
/// Normal Tokio shutdown and absence of a Tokio runtime are supported by the
/// independent release supervisor; they do not terminate a pending release.
#[derive(Clone)]
pub(super) struct ReleaseWatch(watch::Receiver<bool>);

impl ReleaseWatch {
    /// True only once the release has actually completed.
    pub(super) fn released(&self) -> bool {
        *self.0.borrow()
    }

    /// Wait up to `wait` for the release. Returns at once with `false` if
    /// the release can no longer happen (sender dropped unsignalled).
    pub(super) async fn wait(mut self, wait: Duration) -> bool {
        let done = tokio::time::timeout(wait, self.0.wait_for(|released| *released)).await;
        matches!(done, Ok(Ok(_)))
    }
}

/// An unsignalled watch, fulfilled later by [`Resident::release`].
pub(super) fn release_channel() -> (watch::Sender<bool>, ReleaseWatch) {
    let (tx, rx) = watch::channel(false);
    (tx, ReleaseWatch(rx))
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

    pub(super) fn clone_model(&self) -> Arc<dyn Model> {
        Arc::clone(self.model.as_ref().expect("resident model present"))
    }

    pub(super) fn reservation_mut(&mut self) -> &mut Option<ResidentGuard> {
        &mut self.guard
    }

    pub(super) fn only_owner(&self) -> bool {
        Arc::strong_count(self.model.as_ref().expect("resident model present")) == 1
    }

    pub(super) fn retain_budget(mut self) {
        // This failure path may drop its model reference while others still
        // exist, but never credits a budget whose backend is still alive.
        if let Some(guard) = self.guard.take() {
            record_retained("release supervisor unavailable while model still held");
            std::mem::forget(guard);
        }
    }

    /// Return the budget once no request holds the model any more, then
    /// signal `done`. Must be called after the engine dropped its own
    /// reference.
    pub(super) fn release(self, done: watch::Sender<bool>) {
        if self.only_owner() {
            drop(self); // model memory freed, then budget released
            let _ = done.send(true);
            return;
        }
        // The supervisor holds this entire Resident independently of an
        // aborted waiter or dropped Tokio runtime.
        enqueue_release(self, done);
    }
}

/// Retire an abandoned prepared backend through the same panic-safe native
/// model/reservation boundary used for unload and failed registration (#219).
/// The model may still be held by a detached native task.
pub(in crate::models) fn release_prepared_reservation(model: Arc<dyn Model>, guard: ResidentGuard) {
    let (done, _unused_watch) = release_channel();
    Resident::new(model, Some(guard)).release(done);
}
