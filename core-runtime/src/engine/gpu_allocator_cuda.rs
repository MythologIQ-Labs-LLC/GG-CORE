//! Real CUDA device-memory allocator (cudarc 0.19 driver API).
//!
//! Each allocation is an owned, zero-initialised `CudaSlice<u8>` on this
//! allocator's own stream, recorded in a [`Ledger`] under a cap of
//! `total - max(256 MiB, total / 10)` sampled at construction. Allocation
//! takes the process-wide GPU admission gate shared with GGUF offload, checks
//! the ledger cap, then re-samples free device memory and applies the same
//! admission predicate before calling the driver, so a refused request
//! allocates nothing. Construction refuses without a driver or device: there
//! is no CPU fallback.

use std::sync::{Arc, Mutex};

use cudarc::driver::{CudaContext, CudaSlice, CudaStream, DriverError};

use super::cuda::{download, driver, upload, CudaError};
use super::gpu::GpuError;
use super::gpu_admission::{self, device_reserve};
use super::gpu_allocator::{GpuAllocation, GpuAllocator};
use super::gpu_ledger::{self, Ledger};

/// GPU allocator backed by real CUDA device memory.
pub struct CudaGpuAllocator {
    device_index: usize,
    ctx: Arc<CudaContext>,
    stream: Arc<CudaStream>,
    ledger: Mutex<Ledger<CudaSlice<u8>>>,
}

/// Usable cap for a device (`gpu_admission::allocator_capacity`); a device
/// too small to keep the driver reserve refuses.
fn capacity_for(total_bytes: usize) -> Result<usize, GpuError> {
    gpu_admission::allocator_capacity(total_bytes).ok_or_else(|| {
        GpuError::CudaNotAvailable(format!(
            "device reports {total_bytes} bytes, below the driver reserve"
        ))
    })
}

fn unavailable(error: CudaError) -> GpuError {
    GpuError::CudaNotAvailable(error.to_string())
}

fn driver_error(what: &str) -> impl Fn(DriverError) -> GpuError + '_ {
    move |error| GpuError::OperationFailed(format!("CUDA {what}: {error}"))
}

impl CudaGpuAllocator {
    /// Open device `device_index` with an owned stream; refuses without a
    /// usable driver or device.
    pub fn new(device_index: usize) -> Result<Self, GpuError> {
        let count = driver::device_count().map_err(unavailable)?;
        if device_index >= count {
            return Err(GpuError::DeviceNotFound(device_index));
        }
        let ctx = driver::open_device(device_index).map_err(unavailable)?;
        let stream = ctx.new_stream().map_err(driver_error("stream creation"))?;
        let (_, total) = ctx.mem_get_info().map_err(driver_error("memory query"))?;
        let ledger = Mutex::new(Ledger::new(capacity_for(total)?));
        Ok(Self {
            device_index,
            ctx,
            stream,
            ledger,
        })
    }

    /// Bytes this allocator may hold at once.
    pub fn capacity(&self) -> usize {
        gpu_ledger::lock(&self.ledger).map_or(0, |ledger| ledger.cap())
    }

    /// Live (free, total) device memory, after synchronising this stream.
    pub fn device_memory(&self) -> Result<(usize, usize), GpuError> {
        self.stream
            .synchronize()
            .map_err(driver_error("synchronize"))?;
        self.ctx
            .mem_get_info()
            .map_err(driver_error("memory query"))
    }

    /// Run `f` with one live allocation borrowed for the call only. `f` must
    /// not call back into this allocator (the ledger lock is held).
    pub fn with_slice<R>(
        &self,
        allocation: &GpuAllocation,
        f: impl FnOnce(&CudaSlice<u8>) -> R,
    ) -> Result<R, GpuError> {
        let ledger = gpu_ledger::lock(&self.ledger)?;
        Ok(f(ledger.get(allocation.id)?))
    }

    /// Exact-size host-to-device copy into one live allocation.
    pub fn copy_from_host(&self, allocation: &GpuAllocation, data: &[u8]) -> Result<(), GpuError> {
        let mut ledger = gpu_ledger::lock(&self.ledger)?;
        let slice = ledger.get_mut(allocation.id)?;
        upload(&self.stream, data, slice).map_err(copy_failed)
    }

    /// Exact-size device-to-host copy out of one live allocation.
    pub fn copy_to_host(
        &self,
        allocation: &GpuAllocation,
        dest: &mut [u8],
    ) -> Result<(), GpuError> {
        let ledger = gpu_ledger::lock(&self.ledger)?;
        let slice = ledger.get(allocation.id)?;
        download(&self.stream, slice, dest).map_err(copy_failed)
    }

    /// Fresh free-memory admission, then the zero-filled native allocation.
    fn native_alloc(&self, size: usize) -> Result<CudaSlice<u8>, GpuError> {
        let (free, total) = self
            .ctx
            .mem_get_info()
            .map_err(driver_error("memory query"))?;
        if gpu_admission::admit_gpu_working_set(size, &[(free, total)]).is_err() {
            return Err(GpuError::OutOfMemory {
                required: size as u64,
                available: free.saturating_sub(device_reserve(total)) as u64,
            });
        }
        let slice = self
            .stream
            .alloc_zeros::<u8>(size)
            .map_err(|e| GpuError::AllocationFailed(e.to_string()))?;
        self.stream
            .synchronize()
            .map_err(|e| GpuError::AllocationFailed(e.to_string()))?;
        Ok(slice)
    }
}

fn copy_failed(error: CudaError) -> GpuError {
    GpuError::OperationFailed(error.to_string())
}

impl GpuAllocator for CudaGpuAllocator {
    fn allocate(&self, size: usize) -> Result<GpuAllocation, GpuError> {
        let _gate = gpu_admission::lock_gpu_allocation().map_err(GpuError::AllocationFailed)?;
        let id = gpu_ledger::allocate_into(&self.ledger, size, |size| self.native_alloc(size))?;
        Ok(GpuAllocation {
            id,
            size,
            device_index: self.device_index,
        })
    }

    fn deallocate(&self, allocation: &GpuAllocation) -> Result<(), GpuError> {
        let slice = gpu_ledger::release_from(&self.ledger, allocation.id)?;
        drop(slice);
        self.stream
            .synchronize()
            .map_err(driver_error("synchronize after free"))?;
        self.ctx.check_err().map_err(driver_error("deferred free"))
    }

    fn allocated_bytes(&self) -> usize {
        gpu_ledger::lock(&self.ledger).map_or(0, |ledger| ledger.total())
    }
}

impl Drop for CudaGpuAllocator {
    fn drop(&mut self) {
        let ledger = match self.ledger.get_mut() {
            Ok(ledger) => ledger,
            Err(poisoned) => poisoned.into_inner(),
        };
        drop(ledger.drain());
        // Teardown cannot report; surface nothing, but leave no queued frees.
        let _ = self.stream.synchronize();
        let _ = self.ctx.check_err();
    }
}
