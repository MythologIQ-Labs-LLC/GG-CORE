//! Release signal for an unloaded instance (sidecar of
//! `lifecycle_resident.rs`, Section 4 Razor).

use std::time::Duration;

use tokio::sync::watch;

/// Observes whether an unloaded instance has been released. A watch whose
/// sender was dropped without signalling (for example a native destructor
/// panic or unrecoverable supervisor failure) reads as *not* released.
/// Normal Tokio shutdown and absence of a Tokio runtime are supported by the
/// independent release supervisor; they do not terminate a pending release.
#[derive(Clone)]
pub(in crate::models) struct ReleaseWatch(watch::Receiver<bool>);

impl ReleaseWatch {
    /// True only once the release has actually completed.
    pub(in crate::models) fn released(&self) -> bool {
        *self.0.borrow()
    }

    /// Wait up to `wait` for the release. Returns at once with `false` if
    /// the release can no longer happen (sender dropped unsignalled).
    pub(in crate::models) async fn wait(mut self, wait: Duration) -> bool {
        let done = tokio::time::timeout(wait, self.0.wait_for(|released| *released)).await;
        matches!(done, Ok(Ok(_)))
    }
}

/// An unsignalled watch, fulfilled later by [`Resident::release`].
pub(in crate::models) fn release_channel() -> (watch::Sender<bool>, ReleaseWatch) {
    let (tx, rx) = watch::channel(false);
    (tx, ReleaseWatch(rx))
}
