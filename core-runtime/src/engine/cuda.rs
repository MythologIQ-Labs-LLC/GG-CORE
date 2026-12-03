// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! CUDA Backend Implementation
//!
//! Provides GPU acceleration using NVIDIA CUDA. This module implements
//! device detection, memory management, and kernel execution for CUDA GPUs.

pub use cudarc::driver::CudaContext as CudaDevice;
use std::sync::Arc;
use super::{GpuBackend, GpuDevice};
#[path = "cuda_types.rs"]
mod types;
pub use types::{CudaDeviceInfo, CudaError};
#[path = "cuda_buffers.rs"]
mod buffers;
pub use buffers::{CudaMemoryBuffer, CudaExecutionStream, FlashAttention};

/// CUDA Backend - manages CUDA devices and memory
#[cfg(feature = "cuda")]
pub struct CudaBackend {
    /// Available CUDA devices
    devices: Vec<CudaDeviceInfo>,
    /// Active CUDA device handle
    active_device: Option<Arc<CudaDevice>>,
    /// Active device index
    active_index: Option<usize>,
}

#[cfg(feature = "cuda")]
impl CudaBackend {
    /// Create a new CUDA backend
    pub fn new() -> Result<Self, CudaError> {
        let mut backend = Self {
            devices: Vec::new(),
            active_device: None,
            active_index: None,
        };

        backend.detect_devices()?;
        Ok(backend)
    }

    /// Detect all available CUDA devices
    pub fn detect_devices(&mut self) -> Result<(), CudaError> {
        let count = device_count()?;
        let mut devices = Vec::new();
        for i in 0..count {
            let device = CudaDevice::new(i).map_err(|e| CudaError::DeviceNotFound {
                index: i, reason: e.to_string(),
            })?;
            devices.push(Self::query_device_info(i, &device)?);
        }
        self.devices = devices;
        self.active_device = None;
        self.active_index = None;
        Ok(())
    }

    /// Query detailed device information
    fn query_device_info(index: usize, device: &CudaDevice) -> Result<CudaDeviceInfo, CudaError> {
        let (major, minor) = device.compute_capability().map_err(|e| CudaError::Other(e.to_string()))?;
        let compute_major = u32::try_from(major).map_err(|_| CudaError::Other("invalid compute major".into()))?;
        let compute_minor = u32::try_from(minor).map_err(|_| CudaError::Other("invalid compute minor".into()))?;
        let name = device.name().map_err(|e| CudaError::Other(e.to_string()))?;
        let (available, total) = device.mem_get_info().map_err(|e| CudaError::Other(e.to_string()))?;
        if total == 0 || available > total {
            return Err(CudaError::Other("invalid device memory observation".into()));
        }
        let total_memory = total as u64;
        let available_memory = available as u64;

        // Get additional attributes
        let multiprocessor_count = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_MULTIPROCESSOR_COUNT,
            )
            .unwrap_or(0).max(0) as u32;

        let max_threads_per_block = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_MAX_THREADS_PER_BLOCK,
            )
            .unwrap_or(0).max(0) as u32;

        let max_shared_memory_per_block = device.attribute(
            cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_MAX_SHARED_MEMORY_PER_BLOCK
        ).unwrap_or(0).max(0) as u64;

        let memory_clock_rate = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_MEMORY_CLOCK_RATE,
            )
            .unwrap_or(0).max(0) as u32;

        let memory_bus_width = device.attribute(
            cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_GLOBAL_MEMORY_BUS_WIDTH
        ).unwrap_or(0).max(0) as u32;

        let l2_cache_size = device
            .attribute(cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_L2_CACHE_SIZE)
            .unwrap_or(0).max(0) as u64;

        let max_clock_rate = device
            .attribute(cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_CLOCK_RATE)
            .unwrap_or(0).max(0) as u32;

        let unified_memory = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_UNIFIED_ADDRESSING,
            )
            .unwrap_or(0)
            != 0;

        let concurrent_kernels = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_CONCURRENT_KERNELS,
            )
            .unwrap_or(0)
            != 0;

        let cooperative_launch = device
            .attribute(
                cudarc::driver::sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_COOPERATIVE_LAUNCH,
            )
            .unwrap_or(0)
            != 0;

        Ok(CudaDeviceInfo {
            device: GpuDevice {
                backend: GpuBackend::Cuda,
                index,
                name,
                total_memory,
                available_memory,
                compute_capability: Some((compute_major, compute_minor)),
            },
            compute_major,
            compute_minor,
            multiprocessor_count,
            max_threads_per_block,
            max_shared_memory_per_block,
            memory_clock_rate,
            memory_bus_width,
            l2_cache_size,
            max_clock_rate,
            unified_memory,
            concurrent_kernels,
            cooperative_launch,
        })
    }

    /// Select and initialize a CUDA device
    pub fn select_device(&mut self, index: usize) -> Result<Arc<CudaDevice>, CudaError> {
        if !self.devices.iter().any(|info| info.device.index == index) {
            return Err(CudaError::DeviceNotFound {
                index,
                reason: "Device index out of range".to_string(),
            });
        }

        let device = CudaDevice::new(index).map_err(|e| CudaError::DeviceNotFound {
            index,
            reason: format!("Failed to initialize device: {:?}", e),
        })?;

        self.active_device = Some(device.clone());
        self.active_index = Some(index);

        Ok(device)
    }

    /// Get the active device
    pub fn active_device(&self) -> Option<&Arc<CudaDevice>> {
        self.active_device.as_ref()
    }

    /// Get all detected devices
    pub fn devices(&self) -> &[CudaDeviceInfo] {
        &self.devices
    }

    /// Get number of devices
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// Check if any CUDA device is available
    pub fn is_available() -> bool {
        device_count().is_ok()
    }
}

fn device_count() -> Result<usize, CudaError> {
    // SAFETY: probe the operator-installed CUDA driver using cudarc's loader.
    if !unsafe { cudarc::driver::sys::is_culib_present() } {
        return Err(CudaError::DriverNotFound);
    }
    let count = CudaDevice::device_count().map_err(|_| CudaError::DriverNotFound)?;
    if count <= 0 {
        return Err(CudaError::NoDevicesDetected);
    }
    Ok(count as usize)
}

#[cfg(test)]
#[path = "cuda_tests.rs"]
mod tests;
