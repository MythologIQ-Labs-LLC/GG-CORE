//! Process-wide GPU allocation admission, shared by every GG-CORE-owned
//! native GPU allocation path (GGUF offload and the CUDA allocator).
//!
//! Feature-independent: the gate and predicate compile and are tested in
//! every build, so CPU CI exercises the same admission rules the native
//! paths use.

#![cfg_attr(not(any(feature = "gguf", feature = "cuda")), allow(dead_code))]

use std::sync::{Mutex, MutexGuard};

/// One process-wide critical section for GG-CORE-owned native GPU allocations.
/// A model load can commit weights just as a concurrent request allocates a
/// context or a raw device buffer. Checking available VRAM under separate
/// locks permits both callers to act on a stale snapshot. Hold this gate
/// across native model loading AND the post-load context check, across
/// context preflight AND allocation, and across allocator admission AND
/// allocation.
///
/// This does not coordinate external GPU processes or prove that weight bytes
/// fit before llama.cpp begins loading them. That requires separate device
/// mapping and native qualification evidence.
pub(crate) static GPU_ALLOCATION_GATE: Mutex<()> = Mutex::new(());

/// Minimum free-memory reserve for driver/runtime allocations.
pub(crate) const GPU_MIN_HEADROOM: usize = 256 * 1024 * 1024;
/// Reserve at least `total / GPU_HEADROOM_FRACTION` of each device.
pub(crate) const GPU_HEADROOM_FRACTION: usize = 10;

/// Take the shared gate; a poisoned gate refuses (fail closed).
pub(crate) fn lock_gpu_allocation() -> Result<MutexGuard<'static, ()>, String> {
    GPU_ALLOCATION_GATE
        .lock()
        .map_err(|_| "GPU allocation admission mutex poisoned".to_string())
}

/// Driver/runtime reserve for a device: max(256 MiB, total / 10).
pub(crate) fn device_reserve(total_bytes: usize) -> usize {
    (total_bytes / GPU_HEADROOM_FRACTION).max(GPU_MIN_HEADROOM)
}

/// Allocator cap for a device: `total - max(256 MiB, total / 10)`, or `None`
/// when the device is too small to keep that reserve.
#[cfg_attr(not(feature = "cuda"), allow(dead_code))]
pub(crate) fn allocator_capacity(total_bytes: usize) -> Option<usize> {
    total_bytes
        .checked_sub(device_reserve(total_bytes))
        .filter(|cap| *cap > 0)
}

/// Pure admission predicate, shared by native preflight and model-free tests.
///
/// Reserve the larger of 256 MiB and 10% of reported device capacity for
/// driver/runtime allocations. Missing, overflowing and oversubscribed
/// information refuses before any native allocation. Caller-side
/// serialisation (the gate above) covers GG-CORE allocation races within
/// this process.
pub(crate) fn admit_gpu_working_set(
    required_bytes: usize,
    device_memory: &[(usize, usize)],
) -> Result<(), String> {
    if required_bytes == 0 || required_bytes == usize::MAX || device_memory.is_empty() {
        return Err(
            "GPU context admission refused: absent GPU capacity or unbounded working set".into(),
        );
    }
    for &(free_bytes, total_bytes) in device_memory {
        let within_capacity = total_bytes > 0
            && free_bytes > 0
            && free_bytes <= total_bytes
            && required_bytes
                .checked_add(device_reserve(total_bytes))
                .is_some_and(|need| need <= free_bytes);
        if !within_capacity {
            return Err(format!(
                "GPU context admission refused before allocation: estimated {required_bytes} bytes, \
                 device free {free_bytes} bytes, total {total_bytes} bytes; \
                 refusing driver-managed host-memory fallback"
            ));
        }
    }
    Ok(())
}

/// Advisory free memory of the one local offload device, less its
/// driver/runtime reserve. `None` (unknown) when the gate is busy or
/// poisoned, when there is not exactly one device, when the reading is
/// inconsistent, or without the `gguf` feature. Never blocks: the gate is
/// only tried, and it is taken before any native call.
pub(crate) fn device_headroom() -> Option<u64> {
    let _gate = GPU_ALLOCATION_GATE.try_lock().ok()?;
    let (free, total) = single_device()?;
    headroom_of(free, total)
}

/// `free - device_reserve(total)`, saturating; inconsistent readings are unknown.
fn headroom_of(free_bytes: usize, total_bytes: usize) -> Option<u64> {
    if total_bytes == 0 || free_bytes > total_bytes {
        return None;
    }
    u64::try_from(free_bytes.saturating_sub(device_reserve(total_bytes))).ok()
}

#[cfg(feature = "gguf")]
fn single_device() -> Option<(usize, usize)> {
    crate::engine::gguf::single_offload_device_memory()
}

#[cfg(not(feature = "gguf"))]
fn single_device() -> Option<(usize, usize)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;
    const GIB: usize = 1024 * MIB;

    #[test]
    fn reserve_is_the_larger_of_256_mib_and_a_tenth() {
        assert_eq!(device_reserve(0), 256 * MIB);
        assert_eq!(device_reserve(GIB), 256 * MIB);
        assert_eq!(device_reserve(16 * GIB), 16 * GIB / 10);
    }

    #[test]
    fn allocator_cap_keeps_the_reserve_and_refuses_tiny_devices() {
        assert_eq!(allocator_capacity(16 * GIB), Some(16 * GIB - 16 * GIB / 10));
        assert_eq!(allocator_capacity(GIB), Some(GIB - 256 * MIB));
        assert_eq!(allocator_capacity(256 * MIB), None);
        assert_eq!(allocator_capacity(0), None);
    }

    #[test]
    fn predicate_matches_the_documented_reserve_boundary() {
        let total = 16 * GIB;
        let free = 12 * GIB;
        let largest = free - device_reserve(total);
        assert!(admit_gpu_working_set(largest, &[(free, total)]).is_ok());
        assert!(admit_gpu_working_set(largest + 1, &[(free, total)]).is_err());
    }

    #[test]
    fn gate_is_exclusive_across_threads() {
        let held = lock_gpu_allocation().expect("gate");
        let contender = std::thread::spawn(|| GPU_ALLOCATION_GATE.try_lock().is_err());
        assert!(contender.join().expect("thread"));
        drop(held);
    }

    #[test]
    fn headroom_keeps_the_reserve_and_refuses_inconsistent_readings() {
        assert_eq!(
            headroom_of(12 * GIB, 16 * GIB),
            Some((12 * GIB - 16 * GIB / 10) as u64)
        );
        assert_eq!(
            headroom_of(100 * MIB, GIB),
            Some(0),
            "below the reserve saturates"
        );
        assert_eq!(headroom_of(GIB, GIB), Some((GIB - 256 * MIB) as u64));
        assert_eq!(headroom_of(0, 0), None);
        assert_eq!(headroom_of(GIB + 1, GIB), None);
    }

    /// A held gate reads unknown at once; a blocking lock would hang here.
    #[test]
    fn device_headroom_is_unknown_without_blocking_while_the_gate_is_held() {
        let held = lock_gpu_allocation().expect("gate");
        let reader = std::thread::spawn(device_headroom);
        assert_eq!(reader.join().expect("thread"), None);
        drop(held);
    }
}
