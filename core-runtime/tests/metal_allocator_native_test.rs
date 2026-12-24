//! Native Metal allocator characterization (macOS only, UNQUALIFIED).
//!
//! Built only with `metal` on macOS. Every test returns early unless
//! `GG_CORE_NATIVE_METAL=1`, so a CI run without Apple hardware proves
//! nothing and claims nothing. Written in build-first mode and NOT yet run.
//! Run with `--test-threads=1`: working-set deltas assume no concurrent
//! GG-CORE allocation. Evidence is printed as `METALQUAL key=value` lines.

#![cfg(all(feature = "metal", target_os = "macos"))]

use gg_core::engine::{GpuAllocator, GpuError, MetalGpuAllocator};

const MIB: usize = 1024 * 1024;
const N: usize = 64 * MIB;

fn native() -> bool {
    let on = std::env::var("GG_CORE_NATIVE_METAL").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set GG_CORE_NATIVE_METAL=1 on a Metal host");
    }
    on
}

fn report(key: &str, value: impl std::fmt::Display) {
    println!("METALQUAL {key}={value}");
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(17) ^ (i >> 9)) as u8)
        .collect()
}

#[test]
fn allocation_round_trips_and_returns_the_working_set() {
    if !native() {
        return;
    }
    let alloc = MetalGpuAllocator::new(0).expect("Metal device 0");
    report("metal.capacity_bytes", alloc.capacity());
    let (free_before, total) = alloc.device_memory();
    report("metal.working_set", format!("{free_before}/{total}"));
    let a = alloc.allocate(N).expect("64 MiB shared buffer");
    assert_eq!(alloc.allocated_bytes(), N);
    let mut zeros = vec![0xFFu8; N];
    alloc.copy_to_host(&a, &mut zeros).expect("read back");
    assert!(zeros.iter().all(|b| *b == 0), "new buffer is zero-filled");
    let data = pattern(N);
    alloc.copy_from_host(&a, &data).expect("upload");
    let mut back = vec![0u8; N];
    alloc.copy_to_host(&a, &mut back).expect("download");
    assert_eq!(back, data);
    assert!(
        alloc.copy_from_host(&a, &data[..N - 1]).is_err(),
        "exact size"
    );
    alloc.deallocate(&a).expect("free");
    assert!(alloc.deallocate(&a).is_err(), "double free refused");
    assert_eq!(alloc.allocated_bytes(), 0);
    report(
        "metal.working_set_after",
        format!("{:?}", alloc.device_memory()),
    );
    report("metal.round_trip", "PASS");
}

#[test]
fn oversized_and_zero_requests_refuse_without_allocating() {
    if !native() {
        return;
    }
    let alloc = MetalGpuAllocator::new(0).expect("Metal device 0");
    let over = alloc.capacity() + 1;
    assert!(matches!(
        alloc.allocate(over),
        Err(GpuError::OutOfMemory { .. })
    ));
    assert!(matches!(
        alloc.allocate(0),
        Err(GpuError::AllocationFailed(_))
    ));
    assert_eq!(alloc.allocated_bytes(), 0);
    report("metal.refusals", "PASS");
}

#[test]
fn missing_device_index_refuses() {
    if !native() {
        return;
    }
    assert!(matches!(
        MetalGpuAllocator::new(usize::MAX),
        Err(GpuError::DeviceNotFound(_))
    ));
}
