//! A narrow transition barrier for automatic cold switches. Explicit model
//! identifiers never change. Ordinary operator switches retain their contract.
use super::{QueueError, RequestQueue};
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::sync::{OwnedRwLockWriteGuard, RwLockReadGuard};

impl RequestQueue {
    /// Refuse new admissions rather than wait without a request deadline.
    pub(super) fn adaptive_admission(&self) -> Result<RwLockReadGuard<'_, ()>, QueueError> {
        if self.is_closed() {
            return Err(QueueError::ShuttingDown);
        }
        self.adaptive_gate
            .try_read()
            .map_err(|_| QueueError::AdaptiveSwitching)
    }

    /// Production worker owns this through dispatch and completion.
    pub(in crate::scheduler) async fn adaptive_dispatch(&self) -> RwLockReadGuard<'_, ()> {
        self.adaptive_gate.read().await
    }

    /// Do not wait behind native work or discard an accepted request pinned
    /// to the source tier. Escalation additionally requires every live lane
    /// to be empty, rechecked under the exclusive barrier.
    pub(crate) async fn try_adaptive_switch(
        &self,
        from: &str,
        require_idle: bool,
    ) -> Option<OwnedRwLockWriteGuard<()>> {
        let guard = self.adaptive_gate.clone().try_write_owned().ok()?;
        if self.is_closed() || self.has_blocking_pending(from, require_idle).await {
            return None;
        }
        Some(guard)
    }

    async fn has_blocking_pending(&self, from: &str, require_idle: bool) -> bool {
        let main = self.queue.lock().await;
        let streaming = self.streaming.lock().await;
        let typed = self.typed.lock().await;
        let structured = self.structured.lock().await;
        let now = Instant::now();
        let live = |deadline: Option<Instant>| deadline.is_none_or(|at| at > now);
        let blocks = |id: &str| require_idle || id == from;
        main.iter()
            .any(|r| blocks(&r.model_id) && !r.is_cancelled() && live(r.deadline))
            || streaming
                .iter()
                .any(|r| blocks(&r.model_id) && !r.is_cancelled() && live(r.deadline))
            || typed.iter().any(|r| {
                blocks(&r.model_id) && !r.cancelled.load(Ordering::Acquire) && live(r.deadline)
            })
            || structured.iter().any(|r| {
                blocks(&r.request.model_id)
                    && !r.request.is_cancelled()
                    && live(r.request.deadline)
            })
    }

    /// Sleep without holding the dispatch barrier. Register the notification
    /// before observing queue lengths so concurrent enqueue cannot be missed.
    pub(in crate::scheduler) async fn wait_for_pending(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if self.is_closed()
                || self.len().await > 0
                || self.streaming_len().await > 0
                || self.typed_len().await > 0
                || self.structured_len().await > 0
            {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
#[path = "queue_switch_tests.rs"]
mod tests;
