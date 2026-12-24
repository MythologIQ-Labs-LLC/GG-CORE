//! Scheduler-owned pressure, separated by transport mode and operator tiers.
//! No prompt contents, caller-supplied quality labels or raw model IDs leave
//! the queue. This is a point-in-time observation, not a workload attestation.
use super::RequestQueue;
use crate::models::adaptive_policy::AdaptiveTier;
use std::sync::atomic::Ordering;
use std::time::Instant;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueuePressure {
    pub(crate) matching: usize,
    pub(crate) oldest_wait_ms: u64,
    pub(crate) other_pending: usize,
}

impl QueuePressure {
    fn add(&mut self, matched: bool, enqueued: Instant, now: Instant) {
        if matched {
            self.matching += 1;
            let age = u64::try_from(now.saturating_duration_since(enqueued).as_millis())
                .unwrap_or(u64::MAX);
            self.oldest_wait_ms = self.oldest_wait_ms.max(age);
        } else {
            self.other_pending += 1;
        }
    }
}

impl RequestQueue {
    pub(crate) async fn adaptive_pressure(
        &self,
        tiers: &[AdaptiveTier],
        streaming_mode: bool,
    ) -> QueuePressure {
        // Same acquisition order as enqueues; no separate, inconsistent
        // per-lane length snapshots. Workers never hold a lane while running.
        let unary = self.queue.lock().await;
        let streaming = self.streaming.lock().await;
        let typed = self.typed.lock().await;
        let structured = self.structured.lock().await;
        let now = Instant::now();
        let live = |deadline: Option<Instant>| deadline.is_none_or(|at| at > now);
        let tier = |id: &str| tiers.iter().any(|t| t.id == id);
        let mut result = QueuePressure::default();
        for r in unary.iter() {
            if !r.is_cancelled() && live(r.deadline) {
                result.add(!streaming_mode && tier(&r.model_id), r.enqueued_at, now);
            }
        }
        for r in streaming.iter() {
            if !r.is_cancelled() && live(r.deadline) {
                result.add(streaming_mode && tier(&r.model_id), r.enqueued_at, now);
            }
        }
        // No structured/typed evidence mode in the adaptive generation
        // policy. These lanes prevent an idle escalation, never authorize
        // a generation downshift by pretending to be matching work.
        for r in typed.iter() {
            if !r.cancelled.load(Ordering::Acquire) && live(r.deadline) {
                result.other_pending += 1;
            }
        }
        for r in structured.iter() {
            if !r.request.is_cancelled() && live(r.request.deadline) {
                result.other_pending += 1;
            }
        }
        result
    }
}

#[cfg(test)]
#[path = "queue_pressure_tests.rs"]
mod tests;
