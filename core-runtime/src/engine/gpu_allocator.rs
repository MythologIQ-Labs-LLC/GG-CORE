// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! GPU Allocator trait, the mock allocator and the unqualified Metal stub.
//! The real CUDA allocator lives in `gpu_allocator_cuda.rs`.

#[cfg(feature = "metal")]
use std::collections::HashMap;
#[cfg(feature = "metal")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use super::gpu::GpuError;
use super::gpu_ledger::{self, Ledger};

/// A handle representing a GPU memory allocation.
#[derive(Debug, Clone)]
pub struct GpuAllocation {
    pub id: u64,
    pub size: usize,
    pub device_index: usize,
}

/// Trait abstracting GPU memory allocation.
pub trait GpuAllocator: Send + Sync {
    fn allocate(&self, size: usize) -> Result<GpuAllocation, GpuError>;
    fn deallocate(&self, allocation: &GpuAllocation) -> Result<(), GpuError>;
    fn allocated_bytes(&self) -> usize;
}

// -- Mock allocator (testing + CPU accounting) --------------------------------

/// Mock GPU allocator: the shared ledger rules with no device memory behind
/// it. Used by tests and by `GpuManager` for the CPU backend only.
pub struct MockGpuAllocator {
    device_index: usize,
    state: Mutex<Ledger<()>>,
}

impl MockGpuAllocator {
    pub fn new(capacity: usize, device_index: usize) -> Self {
        Self {
            device_index,
            state: Mutex::new(Ledger::new(capacity)),
        }
    }

    /// Count of live (un-freed) allocations — useful for leak detection.
    pub fn leak_count(&self) -> usize {
        gpu_ledger::lock(&self.state).map_or(0, |s| s.live())
    }
}

impl GpuAllocator for MockGpuAllocator {
    /// Overflow-checked (`total + size`), zero-refusing accounting.
    fn allocate(&self, size: usize) -> Result<GpuAllocation, GpuError> {
        let id = gpu_ledger::allocate_into(&self.state, size, |_| Ok(()))?;
        Ok(GpuAllocation {
            id,
            size,
            device_index: self.device_index,
        })
    }

    fn deallocate(&self, allocation: &GpuAllocation) -> Result<(), GpuError> {
        gpu_ledger::release_from(&self.state, allocation.id)
    }

    fn allocated_bytes(&self) -> usize {
        gpu_ledger::lock(&self.state).map_or(0, |s| s.total())
    }
}

// -- Metal allocator stub -----------------------------------------------------

#[cfg(feature = "metal")]
struct MockState {
    allocations: HashMap<u64, usize>,
    total: usize,
}

#[cfg(feature = "metal")]
pub struct MetalGpuAllocator {
    device_index: usize,
    next_id: AtomicU64,
    state: Mutex<MockState>,
    capacity: usize,
}

#[cfg(feature = "metal")]
impl MetalGpuAllocator {
    pub fn new(device_index: usize, capacity: usize) -> Self {
        Self {
            device_index,
            next_id: AtomicU64::new(1),
            state: Mutex::new(MockState {
                allocations: HashMap::new(),
                total: 0,
            }),
            capacity,
        }
    }
}

#[cfg(feature = "metal")]
impl GpuAllocator for MetalGpuAllocator {
    fn allocate(&self, size: usize) -> Result<GpuAllocation, GpuError> {
        // TODO: Replace with metal::Device::new_buffer
        let mut s = self.state.lock().unwrap();
        if s.total + size > self.capacity {
            return Err(GpuError::OutOfMemory {
                required: size as u64,
                available: (self.capacity - s.total) as u64,
            });
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        s.allocations.insert(id, size);
        s.total += size;
        Ok(GpuAllocation {
            id,
            size,
            device_index: self.device_index,
        })
    }

    fn deallocate(&self, allocation: &GpuAllocation) -> Result<(), GpuError> {
        let mut s = self.state.lock().unwrap();
        match s.allocations.remove(&allocation.id) {
            Some(size) => {
                s.total -= size;
                Ok(())
            }
            None => Err(GpuError::AllocationFailed(format!(
                "double-free id={}",
                allocation.id
            ))),
        }
    }

    fn allocated_bytes(&self) -> usize {
        self.state.lock().unwrap().total
    }
}

#[cfg(test)]
#[path = "gpu_allocator_tests.rs"]
mod tests;
