//! Exclusive lease of one prepared slot (sidecar of `context_pool.rs`,
//! Section 4 Razor). Drop resets outside the pool lock, or discards the
//! item *before* requesting its refill (plan v4 B). The lease loop also
//! lives here, with an optional slot preference (prefix-reuse affinity).

use std::time::{Duration, Instant};

use super::{take_live, PoolError, Reusable, Slot, SlotPool, State, POLL};

/// Exclusive use of one slot. Drop resets and returns it, or discards it
/// (panicking thread, taint, or reset failure) and requests a refill.
pub(crate) struct Lease<'p, C: Reusable> {
    pub(super) pool: &'p SlotPool<C>,
    pub(super) index: usize,
    pub(super) item: Option<C>,
    pub(super) tainted: bool,
}

impl<C: Reusable> Lease<'_, C> {
    /// Native state is unknown (decode error, binding mismatch): discard.
    pub(crate) fn taint(&mut self) {
        self.tainted = true;
    }

    pub(crate) fn get_mut(&mut self) -> &mut C {
        self.item.as_mut().expect("leased item present")
    }
}

impl<C: Reusable> Drop for Lease<'_, C> {
    fn drop(&mut self) {
        let Some(mut item) = self.item.take() else {
            return;
        };
        let reason = if std::thread::panicking() {
            "panic while leased"
        } else if self.tainted {
            "native error"
        } else {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| item.reset())) {
                Ok(Ok(())) => return self.pool.put_back(self.index, item),
                Ok(Err(_)) => "reset integrity not established",
                Err(_) => "reset panicked",
            }
        };
        // B: the native item is freed before its refill can be requested.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(item)));
        self.pool.discarded(self.index, reason);
    }
}

impl<C: Reusable> SlotPool<C> {
    /// [`SlotPool::lease`], taking the first live slot `prefer` accepts when
    /// one exists, else the first live slot. `prefer` runs under the pool
    /// lock, so it must be cheap and must not block. A zero `max_wait` never
    /// waits: with no live slot it fails at once (`Exhausted`/`Unavailable`).
    pub(crate) fn lease_preferring(
        &self,
        stop: &dyn Fn() -> bool,
        max_wait: Duration,
        prefer: &dyn Fn(&C) -> bool,
    ) -> Result<Lease<'_, C>, PoolError> {
        let start = Instant::now();
        let mut state = self.lock();
        loop {
            if let Some(index) = take_preferred(&mut state, prefer) {
                let Slot::Live(item) = std::mem::replace(&mut state.slots[index], Slot::Leased)
                else {
                    unreachable!("take_preferred returned a live slot");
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
}

fn take_preferred<C>(state: &mut State<C>, prefer: &dyn Fn(&C) -> bool) -> Option<usize> {
    state
        .slots
        .iter()
        .position(|s| matches!(s, Slot::Live(c) if prefer(c)))
        .or_else(|| take_live(state))
}

#[cfg(test)]
#[path = "context_pool_prefer_tests.rs"]
mod prefer_tests;
