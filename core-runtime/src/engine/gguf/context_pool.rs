//! Exclusive-lease pool of prepared execution slots (worker context reuse
//! plan v4, `docs/integration/GGUF_WORKER_CONTEXT_REUSE_PLAN.md`).
//!
//! Generic and native-free so its invariants are unit-tested with fakes:
//! - a lease never creates; it takes a `Live` slot or waits, cancel-aware;
//! - the pool lock only moves an `Option`: resets run outside it;
//! - every slot transition happens under the lock; only an `Empty` slot can
//!   be claimed for refill, so one slot never has two creations in flight;
//! - a discarded item is dropped *before* its refill is requested.

use std::sync::mpsc::Sender;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Reset back to a request-neutral state; `Err` means integrity unknown.
pub(crate) trait Reusable: Send {
    fn reset(&mut self) -> Result<(), String>;
}

/// After a failed refill, leases fail fast and no new refill is claimed
/// until this long has passed (plan v4 K1/D).
pub(crate) const REFILL_BACKOFF: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(1); // longest wait between stop checks

enum Slot<C> {
    Live(C),
    Leased,
    Empty,
    Refilling,
}

struct State<C> {
    slots: Vec<Slot<C>>,
    last_failure: Option<Instant>,
    discards: u64,
    shutdown: bool,
    refill_tx: Option<Sender<usize>>,
}

/// Why a lease was not granted. Never a reason to create a slot inline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PoolError {
    /// The request was cancelled or passed its deadline while waiting.
    Stopped,
    /// `max_wait` elapsed with every slot leased or refilling (retryable).
    Exhausted,
    /// No slot is live or refilling (capacity 0, or a recent refill failed).
    Unavailable,
}

/// Point-in-time slot counts (logged on every change; plan v3 D).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PoolStatus {
    pub capacity: usize,
    pub live: usize,
    pub leased: usize,
    pub refilling: usize,
    pub empty: usize,
    pub discards: u64,
}

pub(crate) struct SlotPool<C> {
    state: Mutex<State<C>>,
    ready: Condvar,
}

impl<C: Reusable> SlotPool<C> {
    /// A pool whose every slot starts `Live`. `refill_tx` receives the index
    /// of each claimed slot; `None` leaves discarded slots `Empty`.
    pub(crate) fn new(items: Vec<C>, refill_tx: Option<Sender<usize>>) -> Self {
        let slots = items.into_iter().map(Slot::Live).collect();
        Self {
            state: Mutex::new(State {
                slots,
                last_failure: None,
                discards: 0,
                shutdown: false,
                refill_tx,
            }),
            ready: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<C>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Lease a live slot, waiting (cancel-aware) up to `max_wait`.
    pub(crate) fn lease(
        &self,
        stop: &dyn Fn() -> bool,
        max_wait: Duration,
    ) -> Result<Lease<'_, C>, PoolError> {
        let start = Instant::now();
        let mut state = self.lock();
        loop {
            if let Some(index) = take_live(&mut state) {
                let Slot::Live(item) = std::mem::replace(&mut state.slots[index], Slot::Leased)
                else {
                    unreachable!("take_live returned a live slot");
                };
                return Ok(Lease {
                    pool: self,
                    index,
                    item: Some(item),
                    tainted: false,
                });
            }
            self.claim_or_fail_fast(&mut state)?;
            if stop() {
                return Err(PoolError::Stopped);
            }
            if start.elapsed() >= max_wait {
                return Err(PoolError::Exhausted);
            }
            state = self
                .ready
                .wait_timeout(state, POLL)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// No live slot: fail fast, or claim one `Empty` slot for refill.
    fn claim_or_fail_fast(&self, state: &mut State<C>) -> Result<(), PoolError> {
        let busy = state
            .slots
            .iter()
            .any(|s| matches!(s, Slot::Leased | Slot::Refilling));
        let empty = state.slots.iter().position(|s| matches!(s, Slot::Empty));
        let backoff = state
            .last_failure
            .is_some_and(|t| t.elapsed() < REFILL_BACKOFF);
        match empty {
            Some(index) if !backoff && state.refill_tx.is_some() && !state.shutdown => {
                claim(state, index);
                Ok(())
            }
            _ if busy => Ok(()),
            _ => Err(PoolError::Unavailable),
        }
    }

    /// Return a reset item to its own slot and wake one waiter.
    fn put_back(&self, index: usize, item: C) {
        let mut state = self.lock();
        state.slots[index] = Slot::Live(item);
        drop(state);
        self.ready.notify_all();
    }

    /// The item was already dropped: mark the slot and request its refill.
    fn discarded(&self, index: usize, reason: &str) {
        let mut state = self.lock();
        state.discards += 1;
        state.slots[index] = Slot::Empty;
        if state.refill_tx.is_some() && !state.shutdown {
            claim(&mut state, index);
        }
        let status = status_of(&state);
        drop(state);
        self.ready.notify_all();
        tracing::warn!(target: "gg_core::context_pool", slot = index, reason, ?status, "prepared context discarded");
    }

    /// Refiller side: true while slot `index` still awaits creation.
    pub(crate) fn wants_refill(&self, index: usize) -> bool {
        let state = self.lock();
        !state.shutdown && matches!(state.slots.get(index), Some(Slot::Refilling))
    }

    /// Refiller side: install a created item, or record the failure.
    /// Returns an item that must be dropped (shutdown raced the creation).
    pub(crate) fn refilled(&self, index: usize, outcome: Result<C, String>) -> Option<C> {
        let mut state = self.lock();
        let mut late = None;
        match outcome {
            Ok(item) if state.shutdown => {
                state.slots[index] = Slot::Empty;
                late = Some(item);
            }
            Ok(item) => state.slots[index] = Slot::Live(item),
            Err(error) => {
                state.slots[index] = Slot::Empty;
                state.last_failure = Some(Instant::now());
                tracing::error!(target: "gg_core::context_pool", slot = index, %error, "prepared context refill failed");
            }
        }
        let status = status_of(&state);
        drop(state);
        self.ready.notify_all();
        tracing::info!(target: "gg_core::context_pool", ?status, "prepared context pool changed");
        late
    }

    /// Stop claiming refills and close the refill channel (wakes the refiller).
    pub(crate) fn shutdown(&self) {
        let mut state = self.lock();
        state.shutdown = true;
        drop(state.refill_tx.take());
    }

    pub(crate) fn status(&self) -> PoolStatus {
        status_of(&self.lock())
    }

    /// Any slot not live (plan v4 K1): monotone once no lease can occur.
    pub(crate) fn release_may_block(&self) -> bool {
        let status = self.status();
        status.live < status.capacity
    }
}

fn take_live<C>(state: &mut State<C>) -> Option<usize> {
    state.slots.iter().position(|s| matches!(s, Slot::Live(_)))
}

/// `Empty -> Refilling` and send its index; a failed send leaves it `Empty`.
fn claim<C>(state: &mut State<C>, index: usize) {
    let sent = state
        .refill_tx
        .as_ref()
        .is_some_and(|tx| tx.send(index).is_ok());
    state.slots[index] = if sent { Slot::Refilling } else { Slot::Empty };
}

fn status_of<C>(state: &State<C>) -> PoolStatus {
    let mut s = PoolStatus {
        capacity: state.slots.len(),
        discards: state.discards,
        ..PoolStatus::default()
    };
    for slot in &state.slots {
        match slot {
            Slot::Live(_) => s.live += 1,
            Slot::Leased => s.leased += 1,
            Slot::Empty => s.empty += 1,
            Slot::Refilling => s.refilling += 1,
        }
    }
    s
}

#[path = "context_pool_lease.rs"]
mod lease;
pub(crate) use lease::Lease;

#[cfg(test)]
#[path = "context_pool_tests.rs"]
mod tests;
