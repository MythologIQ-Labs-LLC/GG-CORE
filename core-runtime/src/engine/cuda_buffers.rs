//! Owned CUDA buffers and streams using the cudarc 0.19 API.
use super::{CudaDevice, CudaError};
use cudarc::driver::{CudaModule, CudaSlice, CudaStream};
use cudarc::nvrtc::Ptx;
use std::sync::{Arc, Mutex, MutexGuard};

pub struct CudaMemoryBuffer {
    data: Mutex<CudaSlice<u8>>,
    stream: Arc<CudaStream>,
    size: usize,
}

impl CudaMemoryBuffer {
    pub fn alloc(device: Arc<CudaDevice>, size: usize) -> Result<Self, CudaError> {
        if size == 0 {
            return Err(CudaError::AllocationFailed("zero-sized CUDA allocation".into()));
        }
        let stream = device.default_stream();
        let data = stream.alloc_zeros::<u8>(size)
            .map_err(|e| CudaError::AllocationFailed(e.to_string()))?;
        stream.synchronize().map_err(|e| CudaError::AllocationFailed(e.to_string()))?;
        Ok(Self { data: Mutex::new(data), stream, size })
    }

    /// Borrow the owning typed allocation, not an untracked raw address.
    /// Do not call other methods on this buffer while retaining the guard.
    /// Native interop must retain cudarc's pointer/event guard through use.
    pub fn as_ptr(&self) -> Result<MutexGuard<'_, CudaSlice<u8>>, CudaError> {
        self.data.lock().map_err(|_| CudaError::CopyFailed("CUDA buffer lock poisoned".into()))
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn copy_from_host(&self, data: &[u8]) -> Result<(), CudaError> {
        self.check_size(data.len())?;
        let mut dst = self.as_ptr()?;
        self.stream.memcpy_htod(data, &mut *dst).map_err(copy_error)?;
        self.stream.synchronize().map_err(copy_error)
    }

    pub fn copy_to_host(&self, dest: &mut [u8]) -> Result<(), CudaError> {
        self.check_size(dest.len())?;
        let src = self.as_ptr()?;
        self.stream.memcpy_dtoh(&*src, dest).map_err(copy_error)?;
        self.stream.synchronize().map_err(copy_error)
    }

    pub fn copy_from_device(&self, src: &CudaMemoryBuffer) -> Result<(), CudaError> {
        self.check_size(src.size)?;
        if std::ptr::eq(self, src) {
            return Ok(());
        }
        // Acquire locks in address order for opposite-direction copies.
        if (self as *const Self as usize) < (src as *const Self as usize) {
            let mut dst = self.as_ptr()?;
            let source = src.as_ptr()?;
            self.copy_locked(&source, &mut dst)
        } else {
            let source = src.as_ptr()?;
            let mut dst = self.as_ptr()?;
            self.copy_locked(&source, &mut dst)
        }
    }

    fn copy_locked(&self, src: &CudaSlice<u8>, dst: &mut CudaSlice<u8>) -> Result<(), CudaError> {
        self.stream.memcpy_dtod(src, dst).map_err(copy_error)?;
        self.stream.synchronize().map_err(copy_error)
    }

    fn check_size(&self, size: usize) -> Result<(), CudaError> {
        if size != self.size {
            return Err(CudaError::CopyFailed("CUDA buffer size mismatch".into()));
        }
        Ok(())
    }
}

fn copy_error(error: cudarc::driver::DriverError) -> CudaError {
    CudaError::CopyFailed(error.to_string())
}

pub struct CudaExecutionStream {
    stream: Arc<CudaStream>,
}

impl CudaExecutionStream {
    pub fn new(device: Arc<CudaDevice>) -> Result<Self, CudaError> {
        let stream = device.new_stream().map_err(|e| CudaError::ContextCreationFailed(e.to_string()))?;
        Ok(Self { stream })
    }

    pub fn synchronize(&self) -> Result<(), CudaError> {
        self.stream.synchronize().map_err(|e| CudaError::KernelLaunchFailed(e.to_string()))
    }
}

/// Trusted caller-provided compiled kernel loader, not an attention forward path.
pub struct FlashAttention {
    device: Arc<CudaDevice>,
    module: Option<Arc<CudaModule>>,
}

impl FlashAttention {
    pub fn new(device: Arc<CudaDevice>) -> Result<Self, CudaError> {
        let candidate = Self { device, module: None };
        if !candidate.is_supported() {
            return Err(CudaError::Other("Flash Attention requires compute capability 8.0 or higher".into()));
        }
        Ok(candidate)
    }

    pub fn is_supported(&self) -> bool {
        self.device.compute_capability().is_ok_and(|version| version >= (8, 0))
    }

    pub fn load_kernel(&mut self, ptx: &str) -> Result<(), CudaError> {
        if ptx.is_empty() || ptx.as_bytes().contains(&0) {
            return Err(CudaError::ModuleLoadFailed("invalid PTX text".into()));
        }
        let module = self.device.load_module(Ptx::from_src(ptx))
            .map_err(|e| CudaError::ModuleLoadFailed(e.to_string()))?;
        module.load_function("flash_attention")
            .map_err(|e| CudaError::ModuleLoadFailed(e.to_string()))?;
        self.module = Some(module);
        Ok(())
    }
}
