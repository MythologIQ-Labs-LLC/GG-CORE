// Copyright 2024-2026 GG-CORE Contributors
// Licensed under the Apache License, Version 2.0

//! CUDA Backend Implementation
//!
//! Device detection and owned device memory for NVIDIA CUDA GPUs, using the
//! cudarc 0.19 driver API. Every entry point first runs the fail-closed,
//! cached driver probe in `cuda_driver.rs`, so a host without a usable driver
//! receives an error instead of a loader panic.
//!
//! GPU flash attention is not implemented here: llama.cpp's
//! `GGML_OP_FLASH_ATTN_EXT` kernel is selected through `GgufConfig::flash_attn`.

use std::sync::Arc;

pub use cudarc::driver::CudaContext as CudaDevice;

#[path = "cuda_types.rs"]
mod types;
pub use types::{CudaDeviceInfo, CudaError};
#[path = "cuda_buffers.rs"]
mod buffers;
pub(crate) use buffers::{download, upload};
pub use buffers::{CudaExecutionStream, CudaMemoryBuffer};
#[path = "cuda_driver.rs"]
pub(crate) mod driver;
#[path = "cuda_query.rs"]
mod query;

/// CUDA Backend - manages CUDA devices and memory
pub struct CudaBackend {
    /// Available CUDA devices
    devices: Vec<CudaDeviceInfo>,
    /// Active CUDA device handle
    active_device: Option<Arc<CudaDevice>>,
    /// Active device index
    active_index: Option<usize>,
}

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
        let count = driver::device_count()?;
        let mut devices = Vec::with_capacity(count);
        for index in 0..count {
            let device = driver::open_device(index)?;
            devices.push(query::query_device_info(index, &device)?);
        }
        self.devices = devices;
        self.active_device = None;
        self.active_index = None;
        Ok(())
    }

    /// Select and initialize a CUDA device
    pub fn select_device(&mut self, index: usize) -> Result<Arc<CudaDevice>, CudaError> {
        if !self.devices.iter().any(|info| info.device.index == index) {
            return Err(CudaError::DeviceNotFound {
                index,
                reason: "Device index out of range".to_string(),
            });
        }
        let device = driver::open_device(index)?;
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

    /// Check if any CUDA device is available (never panics without a driver).
    pub fn is_available() -> bool {
        driver::device_count().is_ok()
    }
}

#[cfg(test)]
#[path = "cuda_tests.rs"]
mod tests;
