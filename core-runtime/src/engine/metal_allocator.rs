//! Native Metal device-memory allocator (metal 0.28), macOS only.
//!
//! Each allocation is an owned, zero-filled `MTLBuffer` in
//! `StorageModeShared`, recorded in the shared `Ledger` under a cap of
//! `recommended - max(256 MiB, recommended / 10)`, where `recommended` is
//! the device's `recommendedMaxWorkingSetSize` sampled at construction.
//! Allocation takes the process-wide GPU admission gate shared with GGUF
//! offload and the CUDA allocator, checks the ledger cap, then re-samples
//! `recommendedMaxWorkingSetSize - currentAllocatedSize` (which also counts
//! llama.cpp's Metal buffers in this process) and applies the same admission
//! predicate before asking Metal for memory, so a refused request allocates
//! nothing. Construction refuses without a Metal device: there is no CPU
//! fallback and no simulated success.
//!
//! UNQUALIFIED: written against the metal 0.28 source in build-first mode;
//! it has not been compiled or run on Apple hardware. GG-CORE does not claim
//! Metal GPU support until a native macOS run records its evidence.

use std::sync::Mutex;

use metal::foreign_types::ForeignType;
use metal::objc::{msg_send, sel, sel_impl};
use metal::{Buffer, Device, DeviceRef, MTLBuffer, MTLResourceOptions};

use super::{GpuAllocation, GpuAllocator};
use crate::engine::gpu::GpuError;
use crate::engine::gpu_admission::{self, device_reserve};
use crate::engine::gpu_ledger::{self, Ledger};

/// GPU allocator backed by real Metal buffers.
pub struct MetalGpuAllocator {
    device_index: usize,
    device: Device,
    ledger: Mutex<Ledger<Buffer>>,
}

/// The device at `index` in `MTLCopyAllDevices` order (the order
/// `MetalBackend` reports), or the system default for index 0.
fn select_device(index: usize) -> Result<Device, GpuError> {
    if let Some(device) = Device::all().into_iter().nth(index) {
        return Ok(device);
    }
    match (index, Device::system_default()) {
        (0, Some(device)) => Ok(device),
        (0, None) => Err(GpuError::MetalNotAvailable(
            "no Metal device is available; refusing CPU fallback".into(),
        )),
        _ => Err(GpuError::DeviceNotFound(index)),
    }
}

/// (free, total) as the admission predicate sees them: `total` is the
/// recommended working set, `free` what this process has not yet used of it.
fn working_set(device: &DeviceRef) -> (usize, usize) {
    let total = usize::try_from(device.recommended_max_working_set_size()).unwrap_or(0);
    let used = usize::try_from(device.current_allocated_size()).unwrap_or(usize::MAX);
    (total.saturating_sub(used), total)
}

/// `newBufferWithLength:options:` with an explicit nil check. metal 0.28's
/// `DeviceRef::new_buffer` wraps the returned pointer without one, which is
/// undefined behaviour when Metal refuses the allocation.
fn new_shared_buffer(device: &DeviceRef, length: u64) -> Option<Buffer> {
    let options = MTLResourceOptions::StorageModeShared;
    // SAFETY: a valid MTLDevice receiving a documented selector with an
    // NSUInteger length and MTLResourceOptions; it returns a +1 retained
    // MTLBuffer or nil, and `from_ptr` takes over that single reference.
    let raw: *mut MTLBuffer =
        unsafe { msg_send![device, newBufferWithLength: length options: options] };
    if raw.is_null() {
        return None;
    }
    Some(unsafe { Buffer::from_ptr(raw) })
}

impl MetalGpuAllocator {
    /// Open Metal device `device_index`; refuses without a usable device or
    /// when the device is too small to keep the driver reserve.
    pub fn new(device_index: usize) -> Result<Self, GpuError> {
        let device = select_device(device_index)?;
        let (_, total) = working_set(&device);
        let cap = gpu_admission::allocator_capacity(total).ok_or_else(|| {
            GpuError::MetalNotAvailable(format!(
                "Metal device reports a {total}-byte working set, below the driver reserve"
            ))
        })?;
        Ok(Self {
            device_index,
            device,
            ledger: Mutex::new(Ledger::new(cap)),
        })
    }

    /// Bytes this allocator may hold at once.
    pub fn capacity(&self) -> usize {
        gpu_ledger::lock(&self.ledger).map_or(0, |ledger| ledger.cap())
    }

    /// Live (free, total) working-set sample for this device.
    pub fn device_memory(&self) -> (usize, usize) {
        working_set(&self.device)
    }

    /// Exact-size host-to-buffer copy into one live allocation.
    pub fn copy_from_host(&self, allocation: &GpuAllocation, data: &[u8]) -> Result<(), GpuError> {
        let ledger = gpu_ledger::lock(&self.ledger)?;
        let buffer = ledger.get(allocation.id)?;
        let dest = contents(buffer, data.len())?;
        // SAFETY: `dest` addresses at least `data.len()` bytes of shared
        // storage owned by this live buffer; the ledger lock excludes other
        // GG-CORE writers, and host and buffer memory do not overlap.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dest, data.len()) };
        Ok(())
    }

    /// Exact-size buffer-to-host copy out of one live allocation.
    pub fn copy_to_host(
        &self,
        allocation: &GpuAllocation,
        dest: &mut [u8],
    ) -> Result<(), GpuError> {
        let ledger = gpu_ledger::lock(&self.ledger)?;
        let buffer = ledger.get(allocation.id)?;
        let src = contents(buffer, dest.len())?;
        // SAFETY: as in `copy_from_host`, with the direction reversed.
        unsafe { std::ptr::copy_nonoverlapping(src, dest.as_mut_ptr(), dest.len()) };
        Ok(())
    }

    /// Fresh working-set admission, then the zero-filled native buffer.
    fn native_alloc(&self, size: usize) -> Result<Buffer, GpuError> {
        let (free, total) = working_set(&self.device);
        if gpu_admission::admit_gpu_working_set(size, &[(free, total)]).is_err() {
            return Err(GpuError::OutOfMemory {
                required: size as u64,
                available: free.saturating_sub(device_reserve(total)) as u64,
            });
        }
        let length = u64::try_from(size).map_err(|_| refused(size))?;
        if length > self.device.max_buffer_length() {
            return Err(refused(size));
        }
        let buffer = new_shared_buffer(&self.device, length).ok_or_else(|| refused(size))?;
        let base = contents(&buffer, size)?;
        // SAFETY: `base` addresses `size` bytes of this new buffer's shared
        // storage, which no other code can reach yet.
        unsafe { std::ptr::write_bytes(base, 0, size) };
        Ok(buffer)
    }
}

fn refused(size: usize) -> GpuError {
    GpuError::AllocationFailed(format!("Metal refused a {size}-byte shared buffer"))
}

/// Shared-storage base pointer, checked to cover `len` bytes.
fn contents(buffer: &Buffer, len: usize) -> Result<*mut u8, GpuError> {
    let base = buffer.contents().cast::<u8>();
    let covers = usize::try_from(buffer.length()).is_ok_and(|l| l == len);
    if base.is_null() || !covers {
        return Err(GpuError::OperationFailed(format!(
            "Metal buffer of {} bytes cannot serve an exact {len}-byte copy",
            buffer.length()
        )));
    }
    Ok(base)
}

impl GpuAllocator for MetalGpuAllocator {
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
        let buffer = gpu_ledger::release_from(&self.ledger, allocation.id)?;
        // Dropping the owned `Buffer` sends `release`; Metal frees the
        // storage once no command buffer still references it.
        drop(buffer);
        Ok(())
    }

    fn allocated_bytes(&self) -> usize {
        gpu_ledger::lock(&self.ledger).map_or(0, |ledger| ledger.total())
    }
}
