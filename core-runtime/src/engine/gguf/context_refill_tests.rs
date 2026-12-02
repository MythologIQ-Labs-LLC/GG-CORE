//! Refiller invariants with counting fakes (plan v4 K1, B, A).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::context_pool::Reusable;
use super::*;

/// Live fakes (created and not yet dropped) and the peak ever observed.
#[derive(Default)]
struct Census {
    live: AtomicUsize,
    peak: AtomicUsize,
    created_off_refiller: AtomicUsize,
}

struct Counted {
    census: Arc<Census>,
    fail_reset: Arc<AtomicBool>,
}

impl Reusable for Counted {
    fn reset(&mut self) -> Result<(), String> {
        if self.fail_reset.load(Ordering::SeqCst) {
            return Err("forced".into());
        }
        Ok(())
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.census.live.fetch_sub(1, Ordering::SeqCst);
    }
}

fn maker(
    census: Arc<Census>,
    fail: Arc<AtomicBool>,
    delay: Duration,
    initial: usize,
) -> impl FnMut(usize) -> Result<Counted, String> + Send + 'static {
    let mut made = 0usize;
    move |_index| {
        made += 1;
        let refill = made > initial;
        if refill && std::thread::current().name() != Some(REFILL_THREAD) {
            census.created_off_refiller.fetch_add(1, Ordering::SeqCst);
        }
        if refill {
            std::thread::sleep(delay);
        }
        let now = census.live.fetch_add(1, Ordering::SeqCst) + 1;
        census.peak.fetch_max(now, Ordering::SeqCst);
        Ok(Counted {
            census: census.clone(),
            fail_reset: fail.clone(),
        })
    }
}

fn never() -> bool {
    false
}

#[test]
fn discards_are_refilled_on_the_refiller_and_never_exceed_capacity() {
    let census = Arc::new(Census::default());
    let fail = Arc::new(AtomicBool::new(false));
    let prepared = prepare(
        2,
        maker(census.clone(), fail.clone(), Duration::from_millis(20), 2),
    )
    .expect("prepare");
    for _ in 0..10 {
        fail.store(true, Ordering::SeqCst);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| drop(prepared.pool().lease(&never, Duration::from_secs(5))));
            }
        });
        fail.store(false, Ordering::SeqCst);
        let lease = prepared.pool().lease(&never, Duration::from_secs(5));
        assert!(lease.is_ok(), "refilled slot served: {:?}", lease.err());
    }
    wait_until(|| prepared.pool().status().live == 2);
    assert!(
        census.peak.load(Ordering::SeqCst) <= 2,
        "live + creating <= capacity"
    );
    assert_eq!(census.created_off_refiller.load(Ordering::SeqCst), 0);
}

#[test]
fn a_failed_initial_creation_drops_everything_made_so_far() {
    let census = Arc::new(Census::default());
    let fail = Arc::new(AtomicBool::new(false));
    let mut inner = maker(census.clone(), fail, Duration::ZERO, 3);
    let result = prepare(3, move |i| {
        if i == 2 {
            Err("third".into())
        } else {
            inner(i)
        }
    });
    assert!(result.is_err());
    assert_eq!(census.live.load(Ordering::SeqCst), 0);
}

#[test]
fn dropping_the_pool_joins_an_in_flight_refill_and_frees_it() {
    let census = Arc::new(Census::default());
    let fail = Arc::new(AtomicBool::new(true));
    let prepared = prepare(
        1,
        maker(census.clone(), fail, Duration::from_millis(300), 1),
    )
    .expect("prepare");
    drop(
        prepared
            .pool()
            .lease(&never, Duration::ZERO)
            .expect("lease"),
    ); // discard
    wait_until(|| prepared.pool().status().refilling == 1);
    std::thread::sleep(Duration::from_millis(50)); // refiller is creating
    drop(prepared);
    assert_eq!(
        census.live.load(Ordering::SeqCst),
        0,
        "joined before return"
    );
}

#[test]
fn dropping_an_idle_pool_does_not_block() {
    let census = Arc::new(Census::default());
    let fail = Arc::new(AtomicBool::new(false));
    let prepared = prepare(2, maker(census.clone(), fail, Duration::ZERO, 2)).expect("prepare");
    let start = Instant::now();
    drop(prepared);
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(census.live.load(Ordering::SeqCst), 0);
}

fn wait_until(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "condition not reached"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
