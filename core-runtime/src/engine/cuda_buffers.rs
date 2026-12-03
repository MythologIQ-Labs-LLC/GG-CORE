//! Owned CUDA buffers and streams using the cudarc 0.19 API.
use super::{CudaDevice, CudaError};
use cudarc::driver::{CudaSlice, CudaStream};
use std::sync::{Arc, Mutex, MutexGuard};

pub struct CudaMemoryBuffer {
    data: Mutex<CudaSlice<u8>>,
    stream: Arc<CudaStream>,
    size: usize,
}

impl CudaMemoryBuffer {
    pub fn alloc(device: Arc<CudaDevice>, size: usize) -> Result<Self, CudaError> {
        if size == 0 {
            return Err(CudaError::AllocationFailed(
                "zero-sized CUDA allocation".into(),
            ));
        }
        let stream = device.default_stream();
        let data = stream
            .alloc_zeros::<u8>(size)
            .map_err(|e| CudaError::AllocationFailed(e.to_string()))?;
        stream
            .synchronize()
            .map_err(|e| CudaError::AllocationFailed(e.to_string()))?;
        Ok(Self {
            data: Mutex::new(data),
            stream,
            size,
        })
    }

    /// Run `f` with the owning typed allocation borrowed for the call only.
    ///
    /// The borrow cannot escape the closure, so no lock guard or raw device
    /// address outlives it. Native interop must keep cudarc's pointer/event
    /// guard alive inside `f`. Calling another method of this buffer from
    /// inside `f` deadlocks, so `f` must not re-enter the buffer.
    pub fn with_slice<R>(&self, f: impl FnOnce(&CudaSlice<u8>) -> R) -> Result<R, CudaError> {
        let slice = self.lock()?;
        Ok(f(&*slice))
    }

    fn lock(&self) -> Result<MutexGuard<'_, CudaSlice<u8>>, CudaError> {
        self.data
            .lock()
            .map_err(|_| CudaError::CopyFailed("CUDA buffer lock poisoned".into()))
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn copy_from_host(&self, data: &[u8]) -> Result<(), CudaError> {
        self.check_size(data.len())?;
        upload(&self.stream, data, &mut self.lock()?)
    }

    pub fn copy_to_host(&self, dest: &mut [u8]) -> Result<(), CudaError> {
        self.check_size(dest.len())?;
        download(&self.stream, &self.lock()?, dest)
    }

    pub fn copy_from_device(&self, src: &CudaMemoryBuffer) -> Result<(), CudaError> {
        self.check_size(src.size)?;
        if std::ptr::eq(self, src) {
            return Ok(());
        }
        // Acquire locks in address order for opposite-direction copies.
        if (self as *const Self as usize) < (src as *const Self as usize) {
            let mut dst = self.lock()?;
            let source = src.lock()?;
            self.copy_locked(&source, &mut dst)
        } else {
            let source = src.lock()?;
            let mut dst = self.lock()?;
            self.copy_locked(&source, &mut dst)
        }
    }

    fn copy_locked(&self, src: &CudaSlice<u8>, dst: &mut CudaSlice<u8>) -> Result<(), CudaError> {
        self.stream.memcpy_dtod(src, dst).map_err(copy_error)?;
        self.stream.synchronize().map_err(copy_error)
    }

    fn check_size(&self, size: usize) -> Result<(), CudaError> {
        if size != self.size {
            return Err(size_mismatch());
        }
        Ok(())
    }
}

fn copy_error(error: cudarc::driver::DriverError) -> CudaError {
    CudaError::CopyFailed(error.to_string())
}

fn size_mismatch() -> CudaError {
    CudaError::CopyFailed("CUDA buffer size mismatch".into())
}

/// Exact-size host-to-device copy, synchronised before returning, so the
/// host slice is no longer read once this returns.
pub(crate) fn upload(
    stream: &Arc<CudaStream>,
    data: &[u8],
    dst: &mut CudaSlice<u8>,
) -> Result<(), CudaError> {
    if data.len() != dst.len() {
        return Err(size_mismatch());
    }
    stream.memcpy_htod(data, dst).map_err(copy_error)?;
    stream.synchronize().map_err(copy_error)
}

/// Exact-size device-to-host copy, synchronised before returning, so the
/// host slice holds the device bytes once this returns.
pub(crate) fn download(
    stream: &Arc<CudaStream>,
    src: &CudaSlice<u8>,
    dest: &mut [u8],
) -> Result<(), CudaError> {
    if dest.len() != src.len() {
        return Err(size_mismatch());
    }
    stream.memcpy_dtoh(src, dest).map_err(copy_error)?;
    stream.synchronize().map_err(copy_error)
}

pub struct CudaExecutionStream {
    stream: Arc<CudaStream>,
}

impl CudaExecutionStream {
    pub fn new(device: Arc<CudaDevice>) -> Result<Self, CudaError> {
        let stream = device
            .new_stream()
            .map_err(|e| CudaError::ContextCreationFailed(e.to_string()))?;
        Ok(Self { stream })
    }

    pub fn synchronize(&self) -> Result<(), CudaError> {
        self.stream
            .synchronize()
            .map_err(|e| CudaError::KernelLaunchFailed(e.to_string()))
    }
}

/// Compute-capability gate only. It loads no kernel and runs no attention:
/// GPU flash attention is llama.cpp's kernel, selected through `GgufConfig`.
pub struct FlashAttention {
    device: Arc<CudaDevice>,
}

impl FlashAttention {
    pub fn new(device: Arc<CudaDevice>) -> Result<Self, CudaError> {
        let candidate = Self { device };
        if !candidate.is_supported() {
            return Err(CudaError::Other(
                "Flash Attention requires compute capability 8.0 or higher".into(),
            ));
        }
        Ok(candidate)
    }

    pub fn is_supported(&self) -> bool {
        self.device
            .compute_capability()
            .is_ok_and(|version| version >= (8, 0))
    }
}
