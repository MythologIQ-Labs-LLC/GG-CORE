//! Allocation ledger for GPU allocators, generic over the owned buffer type.
//!
//! The CUDA allocator stores `CudaSlice<u8>` buffers here; model-free tests
//! store fake buffers, so every accounting rule (zero size, overflow, cap,
//! double free, unknown id, concurrency) is tested in CPU-only builds.
//!
//! Rules: a request is admitted only when `total + size` neither overflows
//! nor exceeds the cap; the native allocation runs only after admission, and
//! the buffer is recorded only after the native allocation succeeded, all
//! under one ledger lock, so `total` always equals the sum of live buffers.

#![cfg_attr(not(feature = "cuda"), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Mutex;

use super::gpu::GpuError;

/// Live allocations, their byte total and the cap they must stay within.
pub(crate) struct Ledger<B> {
    entries: HashMap<u64, (usize, B)>,
    total: usize,
    cap: usize,
    next_id: u64,
}

impl<B> Ledger<B> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total: 0,
            cap,
            next_id: 1,
        }
    }

    /// Refuse zero-sized, overflowing or over-cap requests before any native call.
    pub(crate) fn admit(&self, size: usize) -> Result<(), GpuError> {
        if size == 0 {
            return Err(GpuError::AllocationFailed(
                "zero-sized GPU allocation".into(),
            ));
        }
        let within = self.total.checked_add(size).is_some_and(|t| t <= self.cap);
        if !within {
            return Err(GpuError::OutOfMemory {
                required: size as u64,
                available: self.cap.saturating_sub(self.total) as u64,
            });
        }
        Ok(())
    }

    /// Record a buffer the native layer allocated after `admit` succeeded.
    fn commit(&mut self, size: usize, buffer: B) -> Result<u64, GpuError> {
        self.admit(size)?;
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| GpuError::AllocationFailed("allocation id space exhausted".into()))?;
        self.entries.insert(id, (size, buffer));
        self.total += size;
        Ok(id)
    }

    /// Remove a live allocation; unknown or already-freed ids refuse.
    pub(crate) fn release(&mut self, id: u64) -> Result<B, GpuError> {
        let (size, buffer) = self.entries.remove(&id).ok_or_else(|| {
            GpuError::AllocationFailed(format!("double-free or unknown allocation id={id}"))
        })?;
        self.total -= size;
        Ok(buffer)
    }

    pub(crate) fn get(&self, id: u64) -> Result<&B, GpuError> {
        self.entries
            .get(&id)
            .map(|(_, buffer)| buffer)
            .ok_or_else(|| unknown(id))
    }

    pub(crate) fn get_mut(&mut self, id: u64) -> Result<&mut B, GpuError> {
        self.entries
            .get_mut(&id)
            .map(|(_, buffer)| buffer)
            .ok_or_else(|| unknown(id))
    }

    /// Take every live buffer (allocator teardown).
    pub(crate) fn drain(&mut self) -> Vec<B> {
        self.total = 0;
        self.entries
            .drain()
            .map(|(_, (_, buffer))| buffer)
            .collect()
    }

    pub(crate) fn total(&self) -> usize {
        self.total
    }

    pub(crate) fn live(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn cap(&self) -> usize {
        self.cap
    }
}

fn unknown(id: u64) -> GpuError {
    GpuError::AllocationFailed(format!("unknown allocation id={id}"))
}

fn poisoned() -> GpuError {
    GpuError::AllocationFailed("GPU allocation ledger poisoned".into())
}

/// Lock a ledger; a poisoned ledger refuses (fail closed).
pub(crate) fn lock<B>(
    ledger: &Mutex<Ledger<B>>,
) -> Result<std::sync::MutexGuard<'_, Ledger<B>>, GpuError> {
    ledger.lock().map_err(|_| poisoned())
}

/// Admit, run the native allocation, then record it, under one ledger lock.
/// A refused request never reaches `native`; a failed `native` records nothing.
pub(crate) fn allocate_into<B>(
    ledger: &Mutex<Ledger<B>>,
    size: usize,
    native: impl FnOnce(usize) -> Result<B, GpuError>,
) -> Result<u64, GpuError> {
    let mut guard = lock(ledger)?;
    guard.admit(size)?;
    let buffer = native(size)?;
    guard.commit(size, buffer)
}

/// Remove one allocation and hand its buffer back for native release.
pub(crate) fn release_from<B>(ledger: &Mutex<Ledger<B>>, id: u64) -> Result<B, GpuError> {
    lock(ledger)?.release(id)
}

#[cfg(test)]
#[path = "gpu_ledger_tests.rs"]
mod tests;
