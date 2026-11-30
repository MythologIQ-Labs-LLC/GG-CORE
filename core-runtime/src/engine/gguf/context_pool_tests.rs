//! Native-free invariants of the prepared slot pool (plan v4 §1, K1, B).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;

struct Fake {
    id: usize,
    fail_reset: Arc<AtomicBool>,
    reset_sleep: Duration,
    resets: Arc<AtomicUsize>,
}

impl Reusable for Fake {
    fn reset(&mut self) -> Result<(), String> {
        std::thread::sleep(self.reset_sleep);
        self.resets.fetch_add(1, Ordering::SeqCst);
        if self.fail_reset.load(Ordering::SeqCst) {
            return Err("forced".into());
        }
        Ok(())
    }
}

fn fakes(n: usize, sleep: Duration) -> (Vec<Fake>, Arc<AtomicBool>, Arc<AtomicUsize>) {
    let fail = Arc::new(AtomicBool::new(false));
    let resets = Arc::new(AtomicUsize::new(0));
    let items = (0..n)
        .map(|id| Fake {
            id,
            fail_reset: fail.clone(),
            reset_sleep: sleep,
            resets: resets.clone(),
        })
        .collect();
    (items, fail, resets)
}

fn never() -> bool {
    false
}
const NEVER: &dyn Fn() -> bool = &never;
const SHORT: Duration = Duration::from_millis(50);

#[test]
fn reuse_returns_the_same_item_after_a_verified_reset() {
    let (items, _, resets) = fakes(1, Duration::ZERO);
    let pool = SlotPool::new(items, None);
    let first = pool.lease(NEVER, SHORT).expect("lease").get_mut().id;
    let second = pool.lease(NEVER, SHORT).expect("lease").get_mut().id;
    assert_eq!((first, second), (0, 0));
    assert_eq!(resets.load(Ordering::SeqCst), 2);
    assert_eq!(pool.status().live, 1);
}

#[test]
fn concurrent_leases_are_exclusive_and_the_extra_one_times_out() {
    let (items, _, _) = fakes(2, Duration::ZERO);
    let pool = SlotPool::new(items, None);
    let mut a = pool.lease(NEVER, SHORT).expect("a");
    let mut b = pool.lease(NEVER, SHORT).expect("b");
    assert_ne!(a.get_mut().id, b.get_mut().id);
    let start = Instant::now();
    assert_eq!(pool.lease(NEVER, SHORT).err(), Some(PoolError::Exhausted));
    assert!(start.elapsed() >= SHORT);
    drop(a);
    assert!(pool.lease(NEVER, SHORT).is_ok());
}

/// Latency budget from stop *publication* to the lease returning: one 1 ms
/// poll plus the ~16 ms Windows timer tick (plan v3 E), with scheduling slack.
const STOP_BOUND: Duration = Duration::from_millis(50);

/// Spin until `cond` holds; the 10 s cap only turns a hang into a failure.
fn spin_until(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(10), "never reached");
        std::thread::yield_now();
    }
}

#[test]
fn a_stop_while_waiting_returns_within_the_platform_poll_bound() {
    let (items, _, _) = fakes(1, Duration::ZERO);
    let pool = SlotPool::new(items, None);
    let held = pool.lease(NEVER, SHORT).expect("held");
    let (stop, checks, seen) = (
        AtomicBool::new(false),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let published = std::sync::OnceLock::new();
    let check = || {
        checks.fetch_add(1, Ordering::SeqCst);
        let raised = stop.load(Ordering::SeqCst);
        seen.fetch_add(usize::from(raised), Ordering::SeqCst);
        raised
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            // Wait-entry: the pool only consults `stop` once it has found no
            // live slot and is about to wait, so one check proves the waiter
            // is inside the wait loop. Time starts when the stop is published.
            spin_until(|| checks.load(Ordering::SeqCst) >= 1);
            published.set(Instant::now()).expect("published once");
            stop.store(true, Ordering::SeqCst);
        });
        let r = pool.lease(&check, Duration::from_secs(10));
        let latency = published.get().expect("stop published").elapsed();
        assert_eq!(r.err(), Some(PoolError::Stopped));
        assert_eq!(
            seen.load(Ordering::SeqCst),
            1,
            "returned on the first raised check"
        );
        assert!(
            latency < STOP_BOUND,
            "stop publication -> return took {latency:?}"
        );
    });
    drop(held);
}

#[test]
fn lease_latency_is_independent_of_a_concurrent_slow_reset() {
    let (items, _, _) = fakes(2, Duration::from_millis(200));
    let pool = SlotPool::new(items, None);
    let slow = pool.lease(NEVER, SHORT).expect("slow");
    std::thread::scope(|s| {
        s.spawn(move || drop(slow)); // 200 ms reset, outside the lock
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        let other = pool.lease(NEVER, SHORT).expect("free slot");
        assert!(
            start.elapsed() < Duration::from_millis(5),
            "{:?}",
            start.elapsed()
        );
        drop(other);
    });
}

#[test]
fn a_reset_failure_discards_and_claims_one_refill() {
    let (items, fail, _) = fakes(1, Duration::ZERO);
    let (tx, rx) = mpsc::channel();
    let pool = SlotPool::new(items, Some(tx));
    fail.store(true, Ordering::SeqCst);
    drop(pool.lease(NEVER, SHORT).expect("lease"));
    let s = pool.status();
    assert_eq!((s.live, s.refilling, s.discards), (0, 1, 1));
    assert_eq!(rx.try_recv(), Ok(0));
    assert!(rx.try_recv().is_err(), "exactly one claim");
}

#[test]
fn a_taint_or_panic_discards_without_reset() {
    let (items, _, resets) = fakes(2, Duration::ZERO);
    let pool = SlotPool::new(items, None);
    pool.lease(NEVER, SHORT).expect("lease").taint();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _lease = pool.lease(NEVER, SHORT).expect("lease");
        panic!("synthetic request panic");
    }));
    assert!(caught.is_err());
    assert_eq!(resets.load(Ordering::SeqCst), 0);
    let s = pool.status();
    assert_eq!((s.live, s.empty, s.discards), (0, 2, 2));
    assert_eq!(pool.lease(NEVER, SHORT).err(), Some(PoolError::Unavailable));
}

#[test]
fn concurrent_lease_triggered_enqueues_claim_each_empty_slot_once() {
    let (tx, rx) = mpsc::channel();
    let pool = SlotPool::<Fake>::new(Vec::new(), Some(tx));
    // Two slots that start Empty: emulate discards with no live item.
    let pool = with_empty_slots(pool, 2);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| drop(pool.lease(NEVER, Duration::from_millis(20))));
        }
    });
    let mut claimed: Vec<usize> = rx.try_iter().collect();
    claimed.sort_unstable();
    assert_eq!(claimed, vec![0, 1], "one claim per empty slot");
    assert_eq!(pool.status().refilling, 2);
}

#[test]
fn a_recent_refill_failure_fails_fast_then_retries_after_backoff() {
    let (tx, rx) = mpsc::channel();
    let pool = with_empty_slots(SlotPool::<Fake>::new(Vec::new(), Some(tx)), 1);
    assert_eq!(
        pool.lease(NEVER, Duration::ZERO).err(),
        Some(PoolError::Exhausted)
    );
    assert_eq!(rx.try_recv(), Ok(0));
    assert!(pool.refilled(0, Err("synthetic".into())).is_none());
    let start = Instant::now();
    assert_eq!(
        pool.lease(NEVER, Duration::from_secs(10)).err(),
        Some(PoolError::Unavailable)
    );
    assert!(start.elapsed() < Duration::from_millis(5), "fail fast");
    assert!(rx.try_recv().is_err(), "no claim inside the backoff");
}

#[test]
fn shutdown_stops_claims_and_late_items_are_returned_for_drop() {
    let (tx, rx) = mpsc::channel();
    let pool = with_empty_slots(SlotPool::<Fake>::new(Vec::new(), Some(tx)), 1);
    let _ = pool.lease(NEVER, Duration::ZERO);
    assert_eq!(rx.try_recv(), Ok(0));
    pool.shutdown();
    assert!(!pool.wants_refill(0), "no creation after shutdown");
    let (mut items, _, _) = fakes(1, Duration::ZERO);
    assert!(
        pool.refilled(0, Ok(items.remove(0))).is_some(),
        "late item handed back"
    );
    assert!(rx.recv().is_err(), "channel closed");
    assert!(pool.release_may_block());
}

/// A pool with `n` `Empty` slots (as after `n` discards with no refiller).
fn with_empty_slots(pool: SlotPool<Fake>, n: usize) -> SlotPool<Fake> {
    let (items, fail, _) = fakes(n, Duration::ZERO);
    let tx = pool.lock().refill_tx.take();
    let pool = SlotPool::new(items, None);
    fail.store(true, Ordering::SeqCst);
    for _ in 0..n {
        drop(pool.lease(NEVER, SHORT).expect("lease"));
    }
    pool.lock().refill_tx = tx;
    pool
}
