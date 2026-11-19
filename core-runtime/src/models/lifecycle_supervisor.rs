//! Process-wide model release supervisor for `ModelLifecycle` (Section 4
//! Razor sidecar of `lifecycle_resident.rs`).
//!
//! A pending model release must outlive Tokio tasks and the runtime itself:
//! detached native inference can still hold its Arc after the async worker is
//! aborted. One process-wide standard thread polls all pending residents,
//! rather than spawning an unbounded thread or cancellation-unsafe async task
//! for each unload (#219).

use std::sync::{mpsc, OnceLock};
use std::time::Duration;

use tokio::sync::watch;

use super::resident::Resident;

/// Poll interval while an unloaded model is still referenced by a request.
const RELEASE_POLL: Duration = Duration::from_millis(25);

static RELEASE_SUPERVISOR: OnceLock<Option<mpsc::Sender<PendingRelease>>> = OnceLock::new();

struct PendingRelease {
    resident: Option<Resident>,
    done: watch::Sender<bool>,
}

impl PendingRelease {
    fn ready(&self) -> bool {
        self.resident.as_ref().is_some_and(Resident::only_owner)
    }

    fn finish(mut self) {
        if let Some(resident) = self.resident.take() {
            // A native model destructor can panic. `Resident` records the
            // retained budget; keep the supervisor alive so other models
            // still drain, and never signal a false release.
            let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(resident)));
            if dropped.is_ok() {
                let _ = self.done.send(true);
            }
        }
    }
}

impl Drop for PendingRelease {
    fn drop(&mut self) {
        let Some(resident) = self.resident.take() else {
            return;
        };
        if resident.only_owner() {
            drop(resident);
        } else {
            // Supervisor unavailable or disconnected: never credit memory
            // while a detached native worker still holds the model.
            resident.retain_budget();
        }
    }
}

/// Hand `resident` to the supervisor. A failed spawn/send must not free
/// still-live model memory: `PendingRelease` then drops through the explicit
/// fail-closed budget-retention path.
pub(super) fn enqueue_release(resident: Resident, done: watch::Sender<bool>) {
    let pending = PendingRelease {
        resident: Some(resident),
        done,
    };
    match release_supervisor() {
        Some(sender) => {
            if let Err(error) = sender.send(pending) {
                drop(error.0);
            }
        }
        None => drop(pending),
    }
}

fn release_supervisor() -> Option<&'static mpsc::Sender<PendingRelease>> {
    RELEASE_SUPERVISOR
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel();
            match std::thread::Builder::new()
                .name("gg-core-release".into())
                .spawn(move || supervise_releases(receiver))
            {
                Ok(thread) => {
                    drop(thread); // detach from Tokio and caller cancellation
                    Some(sender)
                }
                Err(error) => {
                    tracing::error!(
                        target: "gg_core::lifecycle",
                        %error,
                        "model release supervisor unavailable; retain budget"
                    );
                    None
                }
            }
        })
        .as_ref()
}

fn supervise_releases(receiver: mpsc::Receiver<PendingRelease>) {
    let mut pending: Vec<PendingRelease> = Vec::new();
    loop {
        let next = if pending.is_empty() {
            receiver.recv().ok()
        } else {
            receiver.recv_timeout(RELEASE_POLL).ok()
        };
        match next {
            Some(release) => pending.push(release),
            None if pending.is_empty() => break, // disconnected and drained
            None => {}
        }
        drain_ready(&mut pending);
    }
}

fn drain_ready(pending: &mut Vec<PendingRelease>) {
    let mut index = 0;
    while index < pending.len() {
        if pending[index].ready() {
            pending.swap_remove(index).finish();
        } else {
            index += 1;
        }
    }
}
