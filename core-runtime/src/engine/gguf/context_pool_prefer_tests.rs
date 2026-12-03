//! Slot preference of `lease_preferring` (prefix-reuse affinity) and its
//! never-waiting form, with native-free fakes.

use std::time::{Duration, Instant};

use super::super::{PoolError, Reusable, SlotPool};

struct Tagged(u8);

impl Reusable for Tagged {
    fn reset(&mut self) -> Result<(), String> {
        Ok(())
    }
}

fn pool(tags: &[u8]) -> SlotPool<Tagged> {
    SlotPool::new(tags.iter().map(|&t| Tagged(t)).collect(), None)
}

fn never() -> bool {
    false
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn a_matching_live_slot_is_preferred() {
    let p = pool(&[1, 2, 3]);
    let mut lease = p.lease_preferring(&never, WAIT, &|t| t.0 == 2).unwrap();
    assert_eq!(lease.get_mut().0, 2);
    assert_eq!(lease.index, 1);
}

#[test]
fn without_a_match_the_first_live_slot_is_taken() {
    let p = pool(&[1, 2]);
    let first = p.lease_preferring(&never, WAIT, &|t| t.0 == 9).unwrap();
    assert_eq!(first.index, 0);
    let second = p.lease_preferring(&never, WAIT, &|t| t.0 == 9).unwrap();
    assert_eq!(second.index, 1);
}

#[test]
fn a_leased_match_falls_back_to_another_live_slot() {
    let p = pool(&[7, 8]);
    let held = p.lease_preferring(&never, WAIT, &|t| t.0 == 7).unwrap();
    assert_eq!(held.index, 0);
    let other = p.lease_preferring(&never, WAIT, &|t| t.0 == 7).unwrap();
    assert_eq!(other.index, 1, "never waits for the preferred slot");
}

#[test]
fn zero_wait_fails_at_once_when_every_slot_is_leased() {
    let p = pool(&[1]);
    let _held = p.lease_preferring(&never, WAIT, &|_| false).unwrap();
    let start = Instant::now();
    let miss = p.lease_preferring(&never, Duration::ZERO, &|_| true);
    assert!(matches!(miss, Err(PoolError::Exhausted)));
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[test]
fn an_empty_pool_is_unavailable_not_a_wait() {
    let p = pool(&[]);
    let miss = p.lease_preferring(&never, Duration::ZERO, &|_| true);
    assert!(matches!(miss, Err(PoolError::Unavailable)));
}

#[test]
fn a_returned_slot_keeps_its_item_for_the_next_preference() {
    let p = pool(&[4, 5]);
    drop(p.lease_preferring(&never, WAIT, &|t| t.0 == 5).unwrap());
    let again = p.lease_preferring(&never, WAIT, &|t| t.0 == 5).unwrap();
    assert_eq!(again.index, 1);
}
