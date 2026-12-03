//! CUDA device property queries, split out of `CudaBackend` (razor).

use cudarc::driver::sys::CUdevice_attribute as Attr;

use super::{CudaDevice, CudaDeviceInfo, CudaError};
use crate::engine::{GpuBackend, GpuDevice};

/// Compute capability as unsigned (major, minor); negative values refuse.
fn compute_version(device: &CudaDevice) -> Result<(u32, u32), CudaError> {
    let (major, minor) = device.compute_capability().map_err(other)?;
    let major = u32::try_from(major).map_err(|_| invalid("compute major"))?;
    let minor = u32::try_from(minor).map_err(|_| invalid("compute minor"))?;
    Ok((major, minor))
}

/// (available, total) device memory; zero or inconsistent readings refuse.
fn memory_observation(device: &CudaDevice) -> Result<(u64, u64), CudaError> {
    let (available, total) = device.mem_get_info().map_err(other)?;
    if total == 0 || available > total {
        return Err(invalid("device memory observation"));
    }
    Ok((available as u64, total as u64))
}

/// Optional numeric attribute: unsupported or negative reads as zero.
fn attr_u32(device: &CudaDevice, attribute: Attr) -> u32 {
    device
        .attribute(attribute)
        .ok()
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

/// Optional boolean attribute: unsupported reads as `false`.
fn attr_flag(device: &CudaDevice, attribute: Attr) -> bool {
    attr_u32(device, attribute) != 0
}

fn base_device(index: usize, device: &CudaDevice) -> Result<GpuDevice, CudaError> {
    let compute = compute_version(device)?;
    let (available_memory, total_memory) = memory_observation(device)?;
    Ok(GpuDevice {
        backend: GpuBackend::Cuda,
        index,
        name: device.name().map_err(other)?,
        total_memory,
        available_memory,
        compute_capability: Some(compute),
    })
}

/// Query detailed device information for one opened device.
pub(super) fn query_device_info(
    index: usize,
    device: &CudaDevice,
) -> Result<CudaDeviceInfo, CudaError> {
    let base = base_device(index, device)?;
    let (compute_major, compute_minor) = base.compute_capability.unwrap_or_default();
    Ok(CudaDeviceInfo {
        device: base,
        compute_major,
        compute_minor,
        multiprocessor_count: attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_MULTIPROCESSOR_COUNT),
        max_threads_per_block: attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_MAX_THREADS_PER_BLOCK),
        max_shared_memory_per_block: u64::from(attr_u32(
            device,
            Attr::CU_DEVICE_ATTRIBUTE_MAX_SHARED_MEMORY_PER_BLOCK,
        )),
        memory_clock_rate: attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_MEMORY_CLOCK_RATE),
        memory_bus_width: attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_GLOBAL_MEMORY_BUS_WIDTH),
        l2_cache_size: u64::from(attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_L2_CACHE_SIZE)),
        max_clock_rate: attr_u32(device, Attr::CU_DEVICE_ATTRIBUTE_CLOCK_RATE),
        unified_memory: attr_flag(device, Attr::CU_DEVICE_ATTRIBUTE_UNIFIED_ADDRESSING),
        concurrent_kernels: attr_flag(device, Attr::CU_DEVICE_ATTRIBUTE_CONCURRENT_KERNELS),
        cooperative_launch: attr_flag(device, Attr::CU_DEVICE_ATTRIBUTE_COOPERATIVE_LAUNCH),
    })
}

fn other(error: cudarc::driver::DriverError) -> CudaError {
    CudaError::Other(error.to_string())
}

fn invalid(what: &str) -> CudaError {
    CudaError::Other(format!("invalid {what}"))
}
