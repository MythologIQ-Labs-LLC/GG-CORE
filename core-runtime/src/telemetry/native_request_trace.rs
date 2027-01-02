//! Opt-in, request-attributed host timing for ordinary GGUF IPC streaming.
//!
//! This is an observational research trace, not timings of GPU kernels. The
//! scope exists only on the synchronous blocking worker and is never carried
//! across an await. Counts and durations, not prompt/output/token IDs, are
//! exported. A dropped/panicked worker cannot synthesize a complete receipt.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::engine::StreamUsage;
use crate::telemetry::stop_trace::{dropped, STOP_TARGET};

#[derive(Debug)]
struct Measurements {
    start: Instant,
    prefill: Option<(u64, u64, u64, u64)>, // total, fresh, reused, ns
    decode: Option<(u64, u64)>,            // commits, ns
    first: Option<u64>,
    sampled: u64, // non-EOG samples, including one whose send fails
    stop: Option<&'static str>,
    consistent: bool,
}

impl Measurements {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            prefill: None,
            decode: None,
            first: None,
            sampled: 0,
            stop: None,
            consistent: true,
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Measurements>> = const { RefCell::new(None) };
}

fn ns(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn observe(f: impl FnOnce(&mut Measurements)) {
    ACTIVE.with(|active| {
        if let Some(m) = active.borrow_mut().as_mut() {
            f(m);
        }
    });
}

/// Scoped to the synchronous worker; not Send, not retained in a lease.
/// A previous scope is restored even on unwind.
pub(crate) struct Scope {
    request_id: Option<u64>,
    previous: Option<Measurements>,
    _not_send: PhantomData<Rc<()>>,
}

impl Scope {
    pub(crate) fn enter(request_id: Option<u64>) -> Option<Self> {
        ACTIVE.with(|active| {
            let mut slot = active.borrow_mut();
            if request_id.is_none() && slot.is_none() {
                return None;
            }
            // A nested run is unexpected. Suspend the outer state instead
            // of contaminating it, and make it ineligible for acceptance.
            let mut previous = slot.take();
            if let Some(m) = previous.as_mut() {
                m.consistent = false;
            }
            *slot = request_id.map(|_| Measurements::new());
            Some(Self {
                request_id,
                previous,
                _not_send: PhantomData,
            })
        })
    }

    /// Emit once, before the engine sends its terminal. The wire terminal
    /// must separately agree; this is not a claim that it reached the client.
    pub(crate) fn finish(self, usage: Option<&StreamUsage>) {
        let Some(request_id) = self.request_id else {
            return;
        };
        let Some(m) = ACTIVE.with(|active| active.borrow_mut().take()) else {
            return;
        };
        let prompt = m.prefill.map(|p| p.0);
        let fresh = m.prefill.map(|p| p.1);
        let reused = m.prefill.map(|p| p.2);
        let prefill_ns = m.prefill.map(|p| p.3);
        let commits = m.decode.map(|d| d.0);
        let decode_ns = m.decode.map(|d| d.1);
        tracing::info!(
            target: STOP_TARGET,
            schema = 1u64,
            pid = std::process::id(),
            request_id,
            consistent = m.consistent,
            worker_ok = usage.is_some(),
            worker_elapsed_ns = ns(m.start.elapsed()),
            prompt_tokens = prompt,
            prefill_tokens = fresh,
            reused_tokens = reused,
            prefill_ns,
            decode_commits = commits,
            decode_ns,
            native_ttft_ns = m.first,
            sampled_non_eog = m.sampled,
            completion_tokens = usage.and_then(|u| u.completion_tokens),
            terminal_prompt_tokens = usage.and_then(|u| u.prompt_tokens),
            stop_phase = m.stop,
            dropped = dropped(),
            "native request timing"
        );
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|active| {
            let _ = active.replace(self.previous.take());
        });
    }
}

/// Only completed native prefill; aborted or speculative phases stay unknown.
pub(crate) fn prefilled(elapsed: Duration, total: usize, reused: usize) {
    observe(|m| {
        let Some(fresh) = total.checked_sub(reused) else {
            m.consistent = false;
            return;
        };
        let tuple = (total as u64, fresh as u64, reused as u64, ns(elapsed));
        if m.prefill.replace(tuple).is_some() {
            m.consistent = false;
        }
    });
}

/// Only successfully committed single-token decode batches, from Decode::drop.
pub(crate) fn decoded(commits: u64, elapsed: Duration) {
    observe(|m| {
        if m.decode.replace((commits, ns(elapsed))).is_some() {
            m.consistent = false;
        }
    });
}

/// First non-EOG native sample, before sanitization or channel delivery.
pub(crate) fn sampled(non_eog: bool) {
    if non_eog {
        observe(|m| {
            m.sampled = m.sampled.saturating_add(1);
            if m.first.is_none() {
                m.first = Some(ns(m.start.elapsed()));
            }
        });
    }
}

/// First observed cooperative stop checkpoint, not caller-answer time.
pub(crate) fn stopped(phase: &'static str) {
    observe(|m| {
        if m.stop.is_none() {
            m.stop = Some(phase);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_are_distinct_and_eog_is_excluded() {
        let _scope = Scope::enter(Some(7)).unwrap();
        prefilled(Duration::from_nanos(20), 10, 4);
        sampled(false);
        sampled(true);
        sampled(true);
        decoded(1, Duration::from_nanos(3));
        ACTIVE.with(|a| {
            let a = a.borrow();
            let m = a.as_ref().unwrap();
            assert_eq!(m.prefill, Some((10, 6, 4, 20)));
            assert_eq!(m.decode, Some((1, 3)));
            assert_eq!(m.sampled, 2);
            assert!(m.first.is_some());
            assert!(m.consistent);
        });
    }

    #[test]
    fn no_scope_or_reused_worker_can_inherit_a_measurement() {
        prefilled(Duration::from_nanos(1), 1, 0);
        assert!(ACTIVE.with(|a| a.borrow().is_none()));
        {
            let _scope = Scope::enter(Some(9)).unwrap();
            sampled(true);
            stopped("prefill");
        }
        let _next = Scope::enter(Some(10)).unwrap();
        ACTIVE.with(|a| {
            let a = a.borrow();
            let m = a.as_ref().unwrap();
            assert_eq!(m.sampled, 0);
            assert!(m.first.is_none() && m.stop.is_none() && m.prefill.is_none());
        });
    }

    #[test]
    fn independent_threads_and_nested_unwind_restore_scope() {
        let _outer = Scope::enter(Some(1)).unwrap();
        sampled(true);
        std::thread::spawn(|| {
            let _worker = Scope::enter(Some(2)).unwrap();
            decoded(1, Duration::from_nanos(7));
            assert!(ACTIVE.with(|a| a.borrow().as_ref().unwrap().first.is_none()));
        })
        .join()
        .unwrap();
        let _ = std::panic::catch_unwind(|| {
            let _inner = Scope::enter(Some(3)).unwrap();
            sampled(false);
            panic!("exercise scope unwind");
        });
        ACTIVE.with(|a| {
            let a = a.borrow();
            let m = a.as_ref().unwrap();
            assert_eq!(m.sampled, 1);
            assert!(m.decode.is_none());
            assert!(!m.consistent);
        });
    }

    #[test]
    fn untraced_nested_run_suspends_outer_state() {
        let _outer = Scope::enter(Some(1)).unwrap();
        {
            let _untraced = Scope::enter(None).unwrap();
            sampled(true);
            assert!(ACTIVE.with(|a| a.borrow().is_none()));
        }
        ACTIVE.with(|a| {
            let a = a.borrow();
            let m = a.as_ref().unwrap();
            assert_eq!(m.sampled, 0);
            assert!(!m.consistent);
        });
    }

    #[test]
    fn invalid_or_multiple_phase_records_cannot_claim_consistency() {
        let _scope = Scope::enter(Some(10)).unwrap();
        prefilled(Duration::ZERO, 2, 3);
        assert!(!ACTIVE.with(|a| a.borrow().as_ref().unwrap().consistent));
        decoded(0, Duration::ZERO);
        decoded(1, Duration::from_nanos(2));
        assert!(!ACTIVE.with(|a| a.borrow().as_ref().unwrap().consistent));
    }

    #[test]
    fn finish_emits_only_scoped_numeric_facts() {
        use crate::telemetry::stop_trace::test_capture;

        test_capture::install();
        let id = 8_037_181_219_253_301u64;
        let scope = Scope::enter(Some(id)).unwrap();
        prefilled(Duration::from_nanos(20), 8, 3);
        sampled(true);
        sampled(true);
        decoded(1, Duration::from_nanos(5));
        let usage = StreamUsage::measured(8, 2, false);
        scope.finish(Some(&usage));
        assert!(ACTIVE.with(|a| a.borrow().is_none()));
        let records: Vec<_> = test_capture::events()
            .into_iter()
            .filter(|event| event["fields"]["request_id"].as_u64() == Some(id))
            .collect();
        assert_eq!(records.len(), 1);
        let fields = &records[0]["fields"];
        assert_eq!(fields["message"], "native request timing");
        assert_eq!(fields["worker_ok"], true);
        assert_eq!(fields["prompt_tokens"], 8);
        assert_eq!(fields["prefill_tokens"], 5);
        assert_eq!(fields["completion_tokens"], 2);
        assert_eq!(fields["decode_commits"], 1);
        assert!(fields.get("prompt").is_none());
        assert!(fields.get("token").is_none());
        assert!(fields.get("session_id").is_none());
    }

    #[test]
    fn stop_never_invents_completed_prefill_or_decode() {
        let _scope = Scope::enter(Some(4)).unwrap();
        stopped("prefill");
        stopped("decode");
        ACTIVE.with(|a| {
            let a = a.borrow();
            let m = a.as_ref().unwrap();
            assert_eq!(m.stop, Some("prefill"));
            assert!(m.prefill.is_none() && m.decode.is_none() && m.first.is_none());
        });
    }
}
