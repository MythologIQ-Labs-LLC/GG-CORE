//! Native CUDA allocator qualification (review of #318).
//!
//! Built only with `cuda`. Every test returns early unless
//! `GG_CORE_NATIVE_CUDA=1`, so a CPU CI run proves nothing and claims nothing.
//! Run with `--test-threads=1`: the free-memory deltas below assume no other
//! GG-CORE test allocates on the device at the same time. Evidence is printed
//! as `CUDAQUAL key=value` lines.

#![cfg(feature = "cuda")]

use gg_core::engine::{CudaBackend, CudaGpuAllocator, GpuAllocator, GpuError};

const MIB: usize = 1024 * 1024;
/// Allocation size for the round-trip and free-memory checks.
const N: usize = 256 * MIB;
/// Slack for driver bookkeeping when comparing free-memory samples.
const SLACK: usize = 64 * MIB;

fn native() -> bool {
    let on = std::env::var("GG_CORE_NATIVE_CUDA").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set GG_CORE_NATIVE_CUDA=1 on a CUDA host");
    }
    on
}

fn report(key: &str, value: impl std::fmt::Display) {
    println!("CUDAQUAL {key}={value}");
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31) ^ (i >> 11)) as u8)
        .collect()
}

#[test]
fn enumeration_reports_name_compute_capability_and_memory() {
    if !native() {
        return;
    }
    let backend = CudaBackend::new().expect("CUDA driver and device");
    report("device.count", backend.device_count());
    for info in backend.devices() {
        let i = info.device.index;
        report(&format!("device.{i}.name"), &info.device.name);
        report(
            &format!("device.{i}.cc"),
            format!("{}.{}", info.compute_major, info.compute_minor),
        );
        report(&format!("device.{i}.total_bytes"), info.device.total_memory);
        report(
            &format!("device.{i}.free_bytes"),
            info.device.available_memory,
        );
        assert!(info.device.total_memory > 0);
        assert!(info.device.available_memory <= info.device.total_memory);
    }
}

/// Zero fill, byte-exact host round trip, and exact-size refusal.
fn check_round_trip(alloc: &CudaGpuAllocator, a: &gg_core::engine::GpuAllocation) {
    let mut zeros = vec![0xAA_u8; N];
    alloc.copy_to_host(a, &mut zeros).unwrap();
    assert!(zeros.iter().all(|b| *b == 0), "allocation not zero-filled");
    let sent = pattern(N);
    alloc.copy_from_host(a, &sent).unwrap();
    let mut back = vec![0_u8; N];
    alloc.copy_to_host(a, &mut back).unwrap();
    assert!(back == sent, "device round trip not byte-exact");
    report("alloc.roundtrip_bytes", N);
    assert!(alloc.copy_from_host(a, &sent[..N - 1]).is_err());
}

#[test]
fn allocation_round_trips_bytes_and_returns_memory() {
    if !native() {
        return;
    }
    let alloc = CudaGpuAllocator::new(0).expect("CUDA allocator on device 0");
    let (free_before, total) = alloc.device_memory().unwrap();
    report("alloc.cap_bytes", alloc.capacity());
    report("alloc.free_before", free_before);

    let a = alloc.allocate(N).expect("allocate N");
    let (free_held, _) = alloc.device_memory().unwrap();
    report("alloc.free_held", free_held);
    assert!(
        free_held + N <= free_before,
        "free memory did not drop by N"
    );
    assert_eq!(alloc.allocated_bytes(), N);

    check_round_trip(&alloc, &a);

    alloc.deallocate(&a).unwrap();
    assert!(matches!(
        alloc.deallocate(&a),
        Err(GpuError::AllocationFailed(_))
    ));
    let (free_after, _) = alloc.device_memory().unwrap();
    report("alloc.free_after", free_after);
    report("alloc.total_bytes", total);
    assert!(
        free_after + SLACK >= free_before,
        "memory not returned after free"
    );
    assert_eq!(alloc.allocated_bytes(), 0);
}

#[test]
fn over_cap_and_zero_requests_refuse_without_allocating() {
    if !native() {
        return;
    }
    let alloc = CudaGpuAllocator::new(0).expect("CUDA allocator on device 0");
    let (free_before, _) = alloc.device_memory().unwrap();
    let over = alloc.allocate(alloc.capacity() + 1);
    assert!(
        matches!(over, Err(GpuError::OutOfMemory { .. })),
        "{over:?}"
    );
    assert!(alloc.allocate(0).is_err());
    let (free_after, _) = alloc.device_memory().unwrap();
    report("overcap.free_before", free_before);
    report("overcap.free_after", free_after);
    assert_eq!(alloc.allocated_bytes(), 0);
    assert!(
        free_after + SLACK >= free_before,
        "refusal allocated memory"
    );
}

#[test]
fn missing_device_index_refuses() {
    if !native() {
        return;
    }
    let count = CudaBackend::new().expect("CUDA").device_count();
    assert!(matches!(
        CudaGpuAllocator::new(count),
        Err(GpuError::DeviceNotFound(i)) if i == count
    ));
}
