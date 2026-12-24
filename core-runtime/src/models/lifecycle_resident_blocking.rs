//! Off-caller final drop for a model whose release may block (worker context
//! reuse plan v4 K2): one `gg-core-release-blocking` thread per such release,
//! bounded by the number of loaded models with a context not live at release.
//!
//! The thread runs the ordinary drop body ([`finish_drop`]: model, then
//! budget, then `done`). If the thread cannot be spawned, model and budget
//! are both leaked fail-closed and `done` is never signalled: nothing is
//! dropped on the caller, which may be a Tokio executor or the shared
//! release supervisor.

use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use super::finish_drop;
use crate::engine::Model;
use crate::memory::ResidentGuard;

/// Name of the per-release thread (asserted by tests).
pub(in crate::models) const BLOCKING_RELEASE_THREAD: &str = "gg-core-release-blocking";

type Payload = (
    Option<Arc<dyn Model>>,
    Option<ResidentGuard>,
    Option<watch::Sender<bool>>,
);

pub(super) fn drop_elsewhere(
    model: Option<Arc<dyn Model>>,
    guard: Option<ResidentGuard>,
    done: Option<watch::Sender<bool>>,
) {
    // The payload lives in a shared slot, not in the closure: a failed spawn
    // drops the closure on this thread, and must not drop the model with it.
    let slot: Arc<Mutex<Option<Payload>>> = Arc::new(Mutex::new(Some((model, guard, done))));
    let worker = Arc::clone(&slot);
    let spawned = spawn(move || {
        let payload = worker.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some((model, guard, done)) = payload {
            finish_drop(model, guard, done);
        }
    });
    if spawned.is_err() {
        let payload = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some((model, guard, done)) = payload {
            std::mem::forget(model);
            std::mem::forget(guard);
            drop(done); // unsignalled: the release watch reads "not released"
        }
        tracing::error!(
            target: "gg_core::lifecycle",
            "blocking model release thread unavailable; model and budget retained fail-closed"
        );
    }
}

fn spawn(f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    #[cfg(test)]
    if test_hooks::take_spawn_failure() {
        return Err(std::io::Error::other("forced spawn failure (test hook)"));
    }
    std::thread::Builder::new()
        .name(BLOCKING_RELEASE_THREAD.into())
        .spawn(f)
        .map(drop) // detached: it owns the release until done
}

#[cfg(test)]
pub(in crate::models) mod test_hooks {
    use std::sync::atomic::{AtomicBool, Ordering};

    static FAIL_SPAWN: AtomicBool = AtomicBool::new(false);

    /// Make the next blocking-release spawn fail (process-wide; tests using
    /// it hold `lifecycle_resident_blocking_tests::SERIAL`).
    pub(in crate::models) fn fail_next_spawn() {
        FAIL_SPAWN.store(true, Ordering::SeqCst);
    }

    pub(super) fn take_spawn_failure() -> bool {
        FAIL_SPAWN.swap(false, Ordering::SeqCst)
    }
}

#[cfg(test)]
#[path = "lifecycle_resident_blocking_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lifecycle_unreserved_tests.rs"]
mod unreserved_tests;
