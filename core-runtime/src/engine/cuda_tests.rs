use super::*;
use crate::engine::GpuDevice;

#[test]
fn test_cuda_device_info_compute_check() {
    let info = CudaDeviceInfo {
        device: GpuDevice::cpu(),
        compute_major: 8,
        compute_minor: 6,
        multiprocessor_count: 108,
        max_threads_per_block: 1024,
        max_shared_memory_per_block: 49152,
        memory_clock_rate: 5_001_000,
        memory_bus_width: 384,
        l2_cache_size: 12582912,
        max_clock_rate: 1830,
        unified_memory: true,
        concurrent_kernels: true,
        cooperative_launch: true,
    };

    assert!(info.supports_compute(8, 0));
    assert!(info.supports_compute(8, 6));
    assert!(!info.supports_compute(9, 0));
    assert!(info.supports_flash_attention());
}

#[test]
fn test_cuda_device_info_bandwidth() {
    let info = CudaDeviceInfo {
        device: GpuDevice::cpu(),
        compute_major: 8,
        compute_minor: 6,
        multiprocessor_count: 108,
        max_threads_per_block: 1024,
        max_shared_memory_per_block: 49152,
        memory_clock_rate: 5_001_000, // kHz (CU_DEVICE_ATTRIBUTE_MEMORY_CLOCK_RATE)
        memory_bus_width: 384,        // 384 bits
        l2_cache_size: 12582912,
        max_clock_rate: 1830,
        unified_memory: true,
        concurrent_kernels: true,
        cooperative_launch: true,
    };

    // 2 (DDR) * 5001 MHz * 48 bytes / 1000 = ~480 GB/s
    let bandwidth = info.theoretical_bandwidth_gbps();
    assert!(bandwidth > 400.0); // Should be around 480 GB/s
    assert!(bandwidth < 600.0);
}

#[test]
fn test_cuda_error_display() {
    let err = CudaError::DriverNotFound;
    assert!(format!("{}", err).contains("not installed"));

    let err = CudaError::NoDevicesDetected;
    assert!(format!("{}", err).contains("No CUDA-capable"));

    let err = CudaError::DeviceNotFound {
        index: 2,
        reason: "test".to_string(),
    };
    assert!(format!("{}", err).contains("CUDA device 2 not found"));
}
