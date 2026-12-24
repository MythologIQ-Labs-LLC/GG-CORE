use crate::engine::GpuDevice;
use thiserror::Error;

/// CUDA-specific error types
#[derive(Debug, Error)]
pub enum CudaError {
    #[error("CUDA driver not installed or not found")]
    DriverNotFound,

    #[error("CUDA driver refused by the fail-closed loader check: {0}")]
    UntrustedDriver(String),

    #[error("No CUDA-capable devices detected")]
    NoDevicesDetected,

    #[error("CUDA device {index} not found: {reason}")]
    DeviceNotFound { index: usize, reason: String },

    #[error("CUDA memory allocation failed: {0}")]
    AllocationFailed(String),

    #[error("CUDA memory copy failed: {0}")]
    CopyFailed(String),

    #[error("CUDA kernel launch failed: {0}")]
    KernelLaunchFailed(String),

    #[error("CUDA module load failed: {0}")]
    ModuleLoadFailed(String),

    #[error("CUDA context creation failed: {0}")]
    ContextCreationFailed(String),

    #[error("CUDA error: {0}")]
    Other(String),
}

/// CUDA Device Information (extended from base GpuDevice)
#[derive(Debug)]
pub struct CudaDeviceInfo {
    /// Base GPU device info
    pub device: GpuDevice,
    /// CUDA compute capability major version
    pub compute_major: u32,
    /// CUDA compute capability minor version
    pub compute_minor: u32,
    /// Number of streaming multiprocessors
    pub multiprocessor_count: u32,
    /// Maximum threads per block
    pub max_threads_per_block: u32,
    /// Maximum shared memory per block
    pub max_shared_memory_per_block: u64,
    /// Memory clock rate in kHz
    pub memory_clock_rate: u32,
    /// Memory bus width in bits
    pub memory_bus_width: u32,
    /// L2 cache size in bytes
    pub l2_cache_size: u64,
    /// Maximum clock rate in kHz
    pub max_clock_rate: u32,
    /// Whether the device supports unified memory
    pub unified_memory: bool,
    /// Whether the device supports concurrent kernels
    pub concurrent_kernels: bool,
    /// Whether the device supports cooperative launch
    pub cooperative_launch: bool,
}

impl CudaDeviceInfo {
    /// Check if device supports a minimum compute capability
    pub fn supports_compute(&self, major: u32, minor: u32) -> bool {
        (self.compute_major, self.compute_minor) >= (major, minor)
    }

    /// Informational compute-capability check (8.0+). Serving does not gate on
    /// it: llama.cpp decides flash-attention support per backend and model.
    pub fn supports_flash_attention(&self) -> bool {
        self.supports_compute(8, 0)
    }

    /// Get theoretical memory bandwidth in GB/s
    pub fn theoretical_bandwidth_gbps(&self) -> f64 {
        let memory_clock_mhz = self.memory_clock_rate as f64 / 1000.0;
        let bus_width_bytes = self.memory_bus_width as f64 / 8.0;
        // DDR doubles the effective rate
        (2.0 * memory_clock_mhz * bus_width_bytes) / 1_000.0
    }
}
