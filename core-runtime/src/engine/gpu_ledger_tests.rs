//! Model-free ledger tests with a fake buffer type (compile without `cuda`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{allocate_into, lock, release_from, Ledger};
use crate::engine::gpu::GpuError;

/// Fake device buffer that counts how many times it was released natively.
struct FakeBuffer {
    bytes: Vec<u8>,
    released: Arc<AtomicUsize>,
}

impl Drop for FakeBuffer {
    fn drop(&mut self) {
        self.released.fetch_add(1, Ordering::SeqCst);
    }
}

fn fake(released: &Arc<AtomicUsize>) -> impl Fn(usize) -> Result<FakeBuffer, GpuError> + '_ {
    move |size| {
        Ok(FakeBuffer {
            // Bounded: the overflow test records a near-usize::MAX request.
            bytes: vec![0; size.min(4096)],
            released: Arc::clone(released),
        })
    }
}

#[test]
fn zero_sized_request_never_reaches_native_allocation() {
    let ledger = Mutex::new(Ledger::<FakeBuffer>::new(1024));
    let result = allocate_into(&ledger, 0, |_| panic!("native called for zero bytes"));
    assert!(matches!(result, Err(GpuError::AllocationFailed(_))));
    assert_eq!(lock(&ledger).unwrap().total(), 0);
}

#[test]
fn overflowing_and_over_cap_requests_refuse_before_native_allocation() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Mutex::new(Ledger::new(usize::MAX));
    allocate_into(&ledger, usize::MAX - 1, fake(&released)).unwrap();
    let overflow = allocate_into(&ledger, 2, |_| panic!("native called on overflow"));
    assert!(matches!(overflow, Err(GpuError::OutOfMemory { .. })));

    let capped = Mutex::new(Ledger::<FakeBuffer>::new(1024));
    let over = allocate_into(&capped, 1025, |_| panic!("native called over cap"));
    assert!(matches!(
        over,
        Err(GpuError::OutOfMemory {
            required: 1025,
            available: 1024
        })
    ));
}

#[test]
fn exact_cap_is_admitted_and_one_more_byte_is_not() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Mutex::new(Ledger::new(512));
    let id = allocate_into(&ledger, 512, fake(&released)).unwrap();
    assert!(allocate_into(&ledger, 1, fake(&released)).is_err());
    release_from(&ledger, id).unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(lock(&ledger).unwrap().total(), 0);
}

#[test]
fn failed_native_allocation_records_nothing() {
    let ledger = Mutex::new(Ledger::<FakeBuffer>::new(1024));
    let failed = allocate_into(&ledger, 64, |_| {
        Err(GpuError::AllocationFailed("driver refused".into()))
    });
    assert!(failed.is_err());
    let guard = lock(&ledger).unwrap();
    assert_eq!((guard.total(), guard.live()), (0, 0));
}

#[test]
fn double_free_and_unknown_ids_refuse_without_touching_totals() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Mutex::new(Ledger::new(1024));
    let keep = allocate_into(&ledger, 100, fake(&released)).unwrap();
    let id = allocate_into(&ledger, 200, fake(&released)).unwrap();
    release_from(&ledger, id).unwrap();
    assert!(matches!(
        release_from(&ledger, id),
        Err(GpuError::AllocationFailed(_))
    ));
    assert!(matches!(
        release_from(&ledger, 9_999),
        Err(GpuError::AllocationFailed(_))
    ));
    let guard = lock(&ledger).unwrap();
    assert_eq!((guard.total(), guard.live()), (100, 1));
    assert!(guard.get(keep).is_ok() && guard.get(id).is_err());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn borrowed_buffers_are_the_recorded_ones() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Mutex::new(Ledger::new(1024));
    let id = allocate_into(&ledger, 16, fake(&released)).unwrap();
    let mut guard = lock(&ledger).unwrap();
    guard.get_mut(id).unwrap().bytes[3] = 7;
    assert_eq!(guard.get(id).unwrap().bytes.len(), 16);
    assert_eq!(guard.get(id).unwrap().bytes[3], 7);
}

#[test]
fn drain_releases_every_live_buffer() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Mutex::new(Ledger::new(4096));
    for _ in 0..8 {
        allocate_into(&ledger, 64, fake(&released)).unwrap();
    }
    let drained = lock(&ledger).unwrap().drain();
    assert_eq!(drained.len(), 8);
    drop(drained);
    assert_eq!(released.load(Ordering::SeqCst), 8);
    assert_eq!(lock(&ledger).unwrap().total(), 0);
}

const THREADS: usize = 8;
const ROUNDS: usize = 500;
const STRESS_CAP: usize = THREADS * 96;

fn stress_worker(
    ledger: &Mutex<Ledger<FakeBuffer>>,
    released: &Arc<AtomicUsize>,
    t: usize,
) -> usize {
    let mut count = 0;
    for round in 0..ROUNDS {
        let size = 1 + (t * 31 + round * 17) % 128;
        if let Ok(id) = allocate_into(ledger, size, fake(released)) {
            assert!(lock(ledger).unwrap().total() <= STRESS_CAP);
            release_from(ledger, id).unwrap();
            count += 1;
        }
    }
    count
}

#[test]
fn concurrent_alloc_free_stress_keeps_exact_totals_and_cap() {
    let released = Arc::new(AtomicUsize::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::new(STRESS_CAP)));
    let workers: Vec<_> = (0..THREADS)
        .map(|t| {
            let (ledger, released) = (Arc::clone(&ledger), Arc::clone(&released));
            std::thread::spawn(move || stress_worker(&ledger, &released, t))
        })
        .collect();
    let allocated: usize = workers.into_iter().map(|w| w.join().unwrap()).sum();
    let guard = lock(&ledger).unwrap();
    assert_eq!((guard.total(), guard.live()), (0, 0));
    assert_eq!(released.load(Ordering::SeqCst), allocated);
    assert!(allocated > 0);
    assert_eq!(guard.cap(), STRESS_CAP);
}
