//! The status IPC must see what the request path records (#289).

use std::sync::Arc;

use super::StoreRecorder;
use crate::telemetry::MetricsStore;
use crate::telemetry::{record_queue_depth, record_request_failure, record_request_success};

fn recorded(f: impl FnOnce()) -> crate::telemetry::MetricsSnapshot {
    let store = Arc::new(MetricsStore::new());
    let recorder = StoreRecorder::new(Arc::clone(&store));
    metrics::with_local_recorder(&recorder, f);
    store.snapshot()
}

#[test]
fn request_outcomes_reach_the_status_counters_under_base_names() {
    let snap = recorded(|| {
        record_request_success("qwen4", 40, 7);
        record_request_success("other", 20, 3);
        record_request_failure("qwen4", "timeout");
    });
    assert_eq!(snap.counters.get("core_requests_total"), Some(&3));
    assert_eq!(snap.counters.get("core_requests_success"), Some(&2));
    assert_eq!(snap.counters.get("core_requests_failed"), Some(&1));
    assert_eq!(snap.counters.get("core_tokens_output_total"), Some(&10));
    let latency = &snap.histograms["core_inference_latency_ms"];
    assert_eq!(latency.count, 2);
    assert_eq!(latency.sum, 60.0);
}

#[test]
fn gauges_set_and_counters_absolute_never_double_count() {
    let snap = recorded(|| {
        record_queue_depth(4);
        record_queue_depth(1);
        let counter = metrics::counter!("core_arena_resets_total");
        counter.absolute(5);
        counter.absolute(3);
        counter.absolute(8);
        let gauge = metrics::gauge!("core_active_sessions");
        gauge.increment(2.0);
        gauge.decrement(0.5);
    });
    assert_eq!(snap.gauges.get("core_queue_depth"), Some(&1.0));
    assert_eq!(snap.counters.get("core_arena_resets_total"), Some(&8));
    assert_eq!(snap.gauges.get("core_active_sessions"), Some(&1.5));
}
