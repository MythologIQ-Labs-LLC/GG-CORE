// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! GPU Manager - Handles device detection and memory management.
//!
//! Extracted from `gpu.rs` for Section 4 compliance.

use std::sync::Arc;

use super::gpu::{GpuBackend, GpuConfig, GpuDevice, GpuError, GpuMemory};
use super::gpu_allocator::{GpuAllocator, MockGpuAllocator};

/// GPU Manager - Handles device detection and memory management
pub struct GpuManager {
    devices: Vec<GpuDevice>,
    config: GpuConfig,
    active_device: Option<Arc<GpuDevice>>,
    allocator: Arc<dyn GpuAllocator>,
}

/// Accounting capacity of the CPU backend's mock allocator.
const CPU_MOCK_CAPACITY: usize = 1024 * 1024 * 1024;

impl GpuManager {
    /// Create a GPU manager whose allocator matches the configured backend.
    ///
    /// CPU uses the mock accounting allocator. CUDA builds the real
    /// `CudaGpuAllocator` for the selected device and refuses (never falls
    /// back to CPU) when it cannot. Metal uses the
    /// unqualified stub, which refuses every allocation.
    pub fn new(config: GpuConfig) -> Result<Self, GpuError> {
        let placeholder = Arc::new(MockGpuAllocator::new(
            CPU_MOCK_CAPACITY,
            config.device_index,
        ));
        let mut manager = Self::with_allocator(config, placeholder)?;
        if let Some(allocator) = backend_allocator(&manager.config)? {
            manager.allocator = allocator;
        }
        Ok(manager)
    }

    /// Create a GPU manager with a custom allocator.
    pub fn with_allocator(
        config: GpuConfig,
        allocator: Arc<dyn GpuAllocator>,
    ) -> Result<Self, GpuError> {
        let mut manager = Self {
            devices: Vec::new(),
            config,
            active_device: None,
            allocator,
        };
        manager.detect_devices()?;
        manager.select_device()?;
        Ok(manager)
    }

    /// Detect available GPU devices
    pub fn detect_devices(&mut self) -> Result<(), GpuError> {
        self.devices.clear();
        self.devices.push(GpuDevice::cpu());

        #[cfg(feature = "cuda")]
        {
            match self.detect_cuda_devices() {
                Ok(cuda_devices) => self.devices.extend(cuda_devices),
                // A refused driver is reported when CUDA was requested.
                Err(e) if self.config.backend == GpuBackend::Cuda => return Err(e),
                Err(_) => {}
            }
        }

        #[cfg(all(feature = "metal", target_os = "macos"))]
        {
            if let Ok(metal_devices) = self.detect_metal_devices() {
                self.devices.extend(metal_devices);
            }
        }

        if self.devices.len() == 1 && self.config.backend != GpuBackend::Cpu {
            return Err(GpuError::NoDevicesAvailable);
        }

        Ok(())
    }

    /// Select the active device based on configuration.
    ///
    /// Fails closed: a GPU backend whose configured device was not detected
    /// is an error, never a silent switch to the CPU.
    pub fn select_device(&mut self) -> Result<(), GpuError> {
        let device = self
            .devices
            .iter()
            .find(|d| d.backend == self.config.backend && d.index == self.config.device_index)
            .cloned()
            .ok_or(GpuError::DeviceNotFound(self.config.device_index))?;
        self.active_device = Some(Arc::new(device));
        Ok(())
    }

    /// Get the active device
    pub fn active_device(&self) -> Option<&GpuDevice> {
        self.active_device.as_deref()
    }

    /// Get all available devices
    pub fn available_devices(&self) -> &[GpuDevice] {
        &self.devices
    }

    /// Check if GPU is available
    pub fn is_gpu_available(&self) -> bool {
        self.devices.iter().any(|d| d.backend != GpuBackend::Cpu)
    }

    /// Get available GPU backends
    pub fn available_backends(&self) -> Vec<GpuBackend> {
        self.devices
            .iter()
            .map(|d| d.backend)
            .filter(|b| *b != GpuBackend::Cpu)
            .collect()
    }

    /// Allocate GPU memory via the configured allocator.
    pub fn allocate_memory(&self, size: u64) -> Result<GpuMemory, GpuError> {
        let device = self
            .active_device
            .as_ref()
            .ok_or(GpuError::NoDevicesAvailable)?;

        if !device.has_memory(size) {
            return Err(GpuError::OutOfMemory {
                required: size,
                available: device.available_memory,
            });
        }

        let allocation = self.allocator.allocate(size as usize)?;
        Ok(GpuMemory::new_allocated(
            device.clone(),
            allocation,
            self.allocator.clone(),
        ))
    }

    /// Get a reference to the allocator.
    pub fn allocator(&self) -> &Arc<dyn GpuAllocator> {
        &self.allocator
    }

    /// Bytes currently allocated through the allocator.
    pub fn allocated_bytes(&self) -> usize {
        self.allocator.allocated_bytes()
    }

    /// CUDA devices; an absent driver or device is an empty list, a refused
    /// driver (or any other failure) is an error.
    #[cfg(feature = "cuda")]
    fn detect_cuda_devices(&self) -> Result<Vec<GpuDevice>, GpuError> {
        use crate::engine::cuda::{CudaBackend, CudaError};
        match CudaBackend::new() {
            Ok(backend) => Ok(backend
                .devices()
                .iter()
                .map(|info| info.device.clone())
                .collect()),
            Err(CudaError::DriverNotFound | CudaError::NoDevicesDetected) => Ok(Vec::new()),
            Err(e) => Err(GpuError::CudaNotAvailable(e.to_string())),
        }
    }

    #[cfg(all(feature = "metal", target_os = "macos"))]
    fn detect_metal_devices(&self) -> Result<Vec<GpuDevice>, GpuError> {
        use crate::engine::metal::MetalBackend;
        match MetalBackend::new() {
            Ok(metal_backend) => {
                let devices: Vec<GpuDevice> = metal_backend
                    .devices()
                    .iter()
                    .map(|info| info.device.clone())
                    .collect();
                Ok(devices)
            }
            Err(_) => Ok(Vec::new()),
        }
    }
}

/// The real allocator for a GPU backend; `None` keeps the CPU mock.
fn backend_allocator(config: &GpuConfig) -> Result<Option<Arc<dyn GpuAllocator>>, GpuError> {
    match config.backend {
        GpuBackend::Cpu => Ok(None),
        GpuBackend::Cuda => cuda_allocator(config.device_index).map(Some),
        GpuBackend::Metal => metal_allocator(config.device_index).map(Some),
    }
}

#[cfg(feature = "cuda")]
fn cuda_allocator(device_index: usize) -> Result<Arc<dyn GpuAllocator>, GpuError> {
    Ok(Arc::new(super::CudaGpuAllocator::new(device_index)?))
}

#[cfg(not(feature = "cuda"))]
fn cuda_allocator(_device_index: usize) -> Result<Arc<dyn GpuAllocator>, GpuError> {
    Err(GpuError::CudaNotAvailable(
        "CUDA support not compiled".into(),
    ))
}

#[cfg(all(feature = "metal", target_os = "macos"))]
fn metal_allocator(device_index: usize) -> Result<Arc<dyn GpuAllocator>, GpuError> {
    Ok(Arc::new(super::MetalGpuAllocator::new(device_index)?))
}

#[cfg(not(all(feature = "metal", target_os = "macos")))]
fn metal_allocator(_device_index: usize) -> Result<Arc<dyn GpuAllocator>, GpuError> {
    Err(GpuError::MetalNotAvailable(
        "Metal support not compiled".into(),
    ))
}
