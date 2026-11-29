//! Exclusive lease of one prepared slot (sidecar of `context_pool.rs`,
//! Section 4 Razor). Drop resets outside the pool lock, or discards the
//! item *before* requesting its refill (plan v4 B).

use super::{Reusable, SlotPool};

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
