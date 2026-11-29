//! Prepared slot pool plus its off-request-path refiller (plan v4 §3, K1).
//!
//! All initial slots are created by [`prepare`] on the loading thread,
//! before the model is registered. A discarded slot is re-created only by
//! the dedicated `gg-core-ctx-refill` thread, and only for a slot the pool
//! claimed (`Refilling`); a request thread never creates one.
//! Dropping a [`PreparedPool`] shuts the pool, closes the refill channel
//! (waking the refiller at once) and joins it, so the refiller's resources
//! (for GGUF, its `Arc` to the model) are gone when the drop returns.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;

use super::context_pool::{Reusable, SlotPool};

/// Name of the refiller thread (asserted by tests).
pub(crate) const REFILL_THREAD: &str = "gg-core-ctx-refill";

/// A prepared pool and the thread that refills it. Field order matters only
/// for clarity: `Drop` joins the refiller explicitly before the pool drops.
pub(crate) struct PreparedPool<C: Reusable + 'static> {
    refiller: Option<JoinHandle<()>>,
    pool: Arc<SlotPool<C>>,
}

impl<C: Reusable + 'static> PreparedPool<C> {
    pub(crate) fn pool(&self) -> &SlotPool<C> {
        &self.pool
    }
}

/// Create `capacity` items with `make`, then start the refiller.
/// Any creation or thread-spawn failure drops everything made so far.
pub(crate) fn prepare<C, F>(capacity: usize, mut make: F) -> Result<PreparedPool<C>, String>
where
    C: Reusable + 'static,
    F: FnMut(usize) -> Result<C, String> + Send + 'static,
{
    let mut items = Vec::with_capacity(capacity);
    for index in 0..capacity {
        items.push(make(index)?);
    }
    let (tx, rx) = mpsc::channel();
    let pool = Arc::new(SlotPool::new(items, Some(tx)));
    let worker = Arc::clone(&pool);
    let refiller = std::thread::Builder::new()
        .name(REFILL_THREAD.into())
        .spawn(move || refill_loop(&worker, &rx, make))
        .map_err(|e| format!("prepared context refiller unavailable: {e}"))?;
    Ok(PreparedPool {
        refiller: Some(refiller),
        pool,
    })
}

fn refill_loop<C, F>(pool: &SlotPool<C>, rx: &Receiver<usize>, mut make: F)
where
    C: Reusable,
    F: FnMut(usize) -> Result<C, String>,
{
    // `recv` wakes immediately when the pool closes the channel.
    while let Ok(index) = rx.recv() {
        if !pool.wants_refill(index) {
            continue;
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(index)))
            .unwrap_or_else(|_| Err("refill creation panicked".into()));
        drop(pool.refilled(index, outcome));
    }
}

impl<C: Reusable + 'static> Drop for PreparedPool<C> {
    fn drop(&mut self) {
        self.pool.shutdown();
        if let Some(handle) = self.refiller.take() {
            if handle.join().is_err() {
                tracing::error!(target: "gg_core::context_pool", "prepared context refiller panicked");
            }
        }
    }
}

#[cfg(test)]
#[path = "context_refill_tests.rs"]
mod tests;
