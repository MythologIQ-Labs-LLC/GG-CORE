// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! GPU Allocator trait, the mock allocator and the unqualified Metal stub.
//! The real CUDA allocator lives in `gpu_allocator_cuda.rs`.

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

// -- Metal allocator (explicit, unqualified stub) -----------------------------

/// Unqualified Metal allocator stub. Every allocation is refused with
/// `GpuError::MetalNotAvailable`: there is no simulated accounting and no
/// fake success. A native Metal allocator needs Apple hardware to implement
/// and qualify; GG-CORE does not claim Metal GPU support.
#[cfg(all(feature = "metal", target_os = "macos"))]
pub struct MetalGpuAllocator {
    device_index: usize,
}

#[cfg(all(feature = "metal", target_os = "macos"))]
impl MetalGpuAllocator {
    pub fn new(device_index: usize) -> Self {
        Self { device_index }
    }
}

#[cfg(all(feature = "metal", target_os = "macos"))]
impl GpuAllocator for MetalGpuAllocator {
    fn allocate(&self, size: usize) -> Result<GpuAllocation, GpuError> {
        Err(GpuError::MetalNotAvailable(format!(
            "native Metal allocator is not implemented or qualified              (device {}, {size} bytes refused); it requires Apple hardware",
            self.device_index
        )))
    }

    fn deallocate(&self, allocation: &GpuAllocation) -> Result<(), GpuError> {
        Err(GpuError::AllocationFailed(format!(
            "unknown Metal allocation id={} (this stub never allocates)",
            allocation.id
        )))
    }

    fn allocated_bytes(&self) -> usize {
        0
    }
}

#[cfg(test)]
#[path = "gpu_allocator_tests.rs"]
mod tests;
