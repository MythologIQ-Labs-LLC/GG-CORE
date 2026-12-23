//! Fixtures for the adaptive memory gates (tests only): a counting fake
//! readings source and a pure-controller case. All numbers are synthetic.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;

use super::{gguf_catalog, hardware, policy, record};
use crate::models::adaptive_controller::memory_gate::{LowStreak, RoomStreak};
use crate::models::adaptive_controller::{
    decide_explained, AdaptiveSignals, AdaptiveState, Decision, Hold, MemoryInputs, PlanningFacts,
    ResidentView,
};
use crate::models::adaptive_executor::readings::MemoryReadings;
use crate::models::adaptive_policy::AdaptiveSelectionPolicy;
use crate::models::registry::ModelHandle;
use crate::models::selection_evidence::EvidenceRecord;

/// Scripted readings that count every call.
#[derive(Default)]
pub(crate) struct FakeReadings {
    pub(crate) host: Mutex<Option<u64>>,
    pub(crate) device: Mutex<Option<u64>>,
    host_calls: AtomicUsize,
    device_calls: AtomicUsize,
}

impl FakeReadings {
    pub(crate) fn new(host: Option<u64>, device: Option<u64>) -> Arc<Self> {
        let fake = Self::default();
        fake.set_host(host);
        fake.set_device(device);
        Arc::new(fake)
    }

    pub(crate) fn set_host(&self, value: Option<u64>) {
        *self.host.lock().unwrap() = value;
    }

    pub(crate) fn set_device(&self, value: Option<u64>) {
        *self.device.lock().unwrap() = value;
    }

    /// `(host_available calls, device_free calls)` so far.
    pub(crate) fn calls(&self) -> (usize, usize) {
        let load = |count: &AtomicUsize| count.load(Ordering::SeqCst);
        (load(&self.host_calls), load(&self.device_calls))
    }
}

impl MemoryReadings for FakeReadings {
    fn host_available(&self) -> Option<u64> {
        self.host_calls.fetch_add(1, Ordering::SeqCst);
        *self.host.lock().unwrap()
    }

    fn device_free(&self) -> Option<u64> {
        self.device_calls.fetch_add(1, Ordering::SeqCst);
        *self.device.lock().unwrap()
    }
}

/// The resident handle every [`MemoryCase`] decision uses.
pub(crate) const HANDLE: u64 = 7;

/// A pure-controller case over low (q 6000, p95 100, 110 B), mid (q 7500,
/// p95 200, 210 B) and high (q 9000, p95 400, 410 B); footprints are
/// resident plus working bytes.
pub(crate) struct MemoryCase {
    pub(crate) policy: AdaptiveSelectionPolicy,
    pub(crate) records: Vec<EvidenceRecord>,
    pub(crate) state: AdaptiveState,
    pub(crate) start: Instant,
    pub(crate) other_pending: usize,
    pub(crate) active_work: usize,
    /// A tier with no applicable evidence (an unverified identity).
    pub(crate) missing: Option<usize>,
}

impl MemoryCase {
    pub(crate) fn new(value: &Value) -> Self {
        let mut records = vec![record(6_000, 100), record(7_500, 200), record(9_000, 400)];
        records[1].resident_memory_bytes = 200;
        records[2].resident_memory_bytes = 400;
        let start = Instant::now();
        Self {
            policy: policy(value),
            records,
            state: AdaptiveState::new(start),
            start,
            other_pending: 0,
            active_work: 0,
            missing: None,
        }
    }

    /// Decide for resident `who` at queue `depth` and time `at`.
    pub(crate) fn decide(
        &self,
        who: &str,
        depth: usize,
        at: Instant,
        memory: MemoryInputs,
    ) -> Decision {
        let known = |(tier, record)| (Some(tier) != self.missing).then_some(record);
        let evidence: Vec<Option<&EvidenceRecord>> =
            self.records.iter().enumerate().map(known).collect();
        let (hardware, compiled) = (hardware(Some(10_000)), gguf_catalog());
        let facts = PlanningFacts {
            evidence: &evidence,
            hardware: &hardware,
            compiled: &compiled,
            budget_bytes: 10_000,
            require_streaming: false,
        };
        let signals = AdaptiveSignals {
            now: at,
            queue_depth: depth,
            oldest_wait_ms: 0,
            other_pending: self.other_pending,
            active_work: self.active_work,
            memory,
        };
        let resident = ResidentView {
            model_id: who,
            handle: ModelHandle::new(HANDLE),
            custody_verified: true,
        };
        decide_explained(&self.policy, &self.state, signals, resident, &facts)
    }
}

pub(crate) fn hold_of(decision: Decision) -> Hold {
    match decision {
        Decision::Hold(hold) => hold,
        Decision::Switch { to_tier, .. } => panic!("unexpected switch to tier {to_tier}"),
    }
}

/// A room streak for [`HANDLE`] toward `target`.
pub(crate) fn room(target: usize, since: Instant, samples: u32) -> Option<RoomStreak> {
    Some(RoomStreak {
        handle: ModelHandle::new(HANDLE),
        target,
        since,
        samples,
    })
}

/// A low-memory streak for [`HANDLE`].
pub(crate) fn low(since: Instant, samples: u32) -> Option<LowStreak> {
    Some(LowStreak {
        handle: ModelHandle::new(HANDLE),
        since,
        samples,
    })
}
