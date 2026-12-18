//! Status producer and quantile contract regression tests.

use super::*;

#[test]
fn cli_model_status_preserves_daemon_average_without_dividing_twice() {
    use crate::ipc::protocol::{ModelInfo, ModelsListResponse};

    let make_model = |name: &str, state: &str| ModelInfo {
        handle_id: 42,
        model_id: None,
        name: name.to_string(),
        format: "gguf".to_string(),
        size_bytes: 100,
        memory_bytes: 200,
        state: state.to_string(),
        request_count: 10,
        avg_latency_ms: 40.0,
        loaded_at: "2026-11-18T00:00:00Z".to_string(),
        capabilities: Vec::new(),
    };
    let response = ModelsListResponse {
        models: vec![make_model("ready", "ready"), make_model("bad", "new-state")],
        total_memory_bytes: 400,
    };
    let models = build_models_list(&Some(response));
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].avg_latency_ms, 40.0);
    assert_eq!(models[0].state, ModelState::Ready);
    assert_eq!(models[1].avg_latency_ms, 40.0);
    assert_eq!(models[1].state, ModelState::Error);
}

#[test]
fn status_from_partial_ipc_is_degraded_not_healthy() {
    use crate::health::{HealthReport, HealthState as RuntimeHealthState};
    use crate::ipc::protocol::ModelsListResponse;
    use crate::telemetry::MetricsSnapshot;
    use std::collections::HashMap;

    let snapshot = MetricsSnapshot {
        counters: HashMap::new(),
        gauges: HashMap::new(),
        histograms: HashMap::new(),
        bucketed_histograms: HashMap::new(),
    };
    let empty_models = ModelsListResponse {
        models: Vec::new(),
        total_memory_bytes: 0,
    };
    let healthy_report = HealthReport {
        state: RuntimeHealthState::Healthy,
        ready: true,
        accepting_requests: true,
        models_loaded: 0,
        memory_used_bytes: 0,
        queue_depth: 0,
        uptime_secs: 10,
    };

    let mut queued = healthy_report.clone();
    queued.queue_depth = 3;
    let busy = build_status(true, Some(queued), Some(snapshot.clone()), None);
    assert_eq!(busy.scheduler.queue_depth, 3);
    assert_eq!(busy.scheduler.pending_requests, 3);

    // A healthy daemon with successful empty responses is healthy.
    let complete = build_status(
        true,
        Some(healthy_report.clone()),
        Some(snapshot.clone()),
        Some(empty_models.clone()),
    );
    assert_eq!(complete.health, HealthState::Healthy);
    assert!(complete.recent_events.is_empty());

    // Failed IPC reads previously became plausible empty/zero values while
    // health stayed Healthy. Do not misrepresent missing evidence as zero use.
    let missing_metrics = build_status(
        true,
        Some(healthy_report.clone()),
        None,
        Some(empty_models.clone()),
    );
    assert_eq!(missing_metrics.health, HealthState::Degraded);
    assert_eq!(missing_metrics.recent_events.len(), 1);
    assert!(missing_metrics.recent_events[0]
        .message
        .contains("Metrics IPC"));

    let missing_models = build_status(
        true,
        Some(healthy_report.clone()),
        Some(snapshot.clone()),
        None,
    );
    assert_eq!(missing_models.health, HealthState::Degraded);
    assert_eq!(missing_models.recent_events.len(), 1);
    assert!(missing_models.recent_events[0]
        .message
        .contains("Models IPC"));

    let both_missing = build_status(true, Some(healthy_report.clone()), None, None);
    assert_eq!(both_missing.health, HealthState::Degraded);
    assert_eq!(both_missing.recent_events.len(), 2);
    let serialized = serde_json::to_value(&both_missing).unwrap();
    assert_eq!(serialized["health"], "degraded");
    // Failed IPC must not masquerade as a complete healthy report.
    // The percentile representation is verified by its separate contract test.
    assert_eq!(serialized["recent_events"][0]["severity"], "warning");

    // A negative health report is not overridden by successfully fetched
    // metrics/models, nor does degraded partial telemetry hide it.
    let mut unhealthy_report = healthy_report.clone();
    unhealthy_report.state = RuntimeHealthState::Unhealthy;
    unhealthy_report.ready = false;
    unhealthy_report.accepting_requests = false;
    let unhealthy = build_status(
        false,
        Some(unhealthy_report),
        Some(snapshot),
        Some(empty_models),
    );
    assert_eq!(unhealthy.health, HealthState::Unhealthy);
    assert!(unhealthy.recent_events.is_empty());

    // Full health responses use `ok=ready`. A queue-saturation or
    // require-model condition is degraded, not actually unhealthy.
    let degraded_report = HealthReport {
        state: RuntimeHealthState::Degraded,
        ready: false,
        accepting_requests: true,
        ..healthy_report.clone()
    };
    let degraded = build_status(
        false,
        Some(degraded_report),
        Some(MetricsSnapshot {
            counters: HashMap::new(),
            gauges: HashMap::new(),
            histograms: HashMap::new(),
            bucketed_histograms: HashMap::new(),
        }),
        Some(ModelsListResponse {
            models: Vec::new(),
            total_memory_bytes: 0,
        }),
    );
    assert_eq!(degraded.health, HealthState::Degraded);

    // A full health check returning no full report is incomplete even if
    // the daemon replied with ok=true and other IPC reads succeeded.
    let no_report = build_status(true, None, None, None);
    assert_eq!(no_report.health, HealthState::Degraded);
    assert_eq!(no_report.recent_events.len(), 3);
    assert!(no_report.recent_events[0].message.contains("Full health"));

    // An unhealthy daemon always takes precedence over missing diagnostics.
    let unhealthy_no_report = build_status(false, None, None, None);
    assert_eq!(unhealthy_no_report.health, HealthState::Unhealthy);
}

// Quantiles must not be synthesized from a min/max-only IPC histogram.
#[test]
fn test_missing_quantiles_display_as_unavailable() {
    assert_eq!(display_quantile(None), "N/A");
    assert_eq!(display_quantile(Some(0.0)), "0.0ms");
    assert_eq!(display_quantile(Some(f64::NAN)), "N/A");
    assert_eq!(display_quantile(Some(f64::INFINITY)), "N/A");
    assert_eq!(display_quantile(Some(-1.0)), "N/A");
}

#[test]
fn status_never_invents_quantiles_from_min_max_snapshot() {
    use crate::telemetry::{HistogramSummary, MetricsSnapshot};
    use std::collections::HashMap;

    let mut histograms = HashMap::new();
    histograms.insert(
        "core_inference_latency_ms".to_string(),
        HistogramSummary {
            count: 10,
            sum: 1_000.0,
            min: 1.0,
            max: 500.0,
        },
    );
    let metrics = MetricsSnapshot {
        counters: HashMap::new(),
        gauges: HashMap::new(),
        histograms,
        bucketed_histograms: HashMap::new(),
    };
    let status = build_status(true, None, Some(metrics), None);
    assert_eq!(status.requests.avg_latency_ms, 100.0);
    assert_eq!(status.requests.p50_latency_ms, None);
    assert_eq!(status.requests.p95_latency_ms, None);
    assert_eq!(status.requests.p99_latency_ms, None);

    let serialized = serde_json::to_value(&status).unwrap();
    assert!(serialized["requests"]["p50_latency_ms"].is_null());
    assert!(serialized["requests"]["p95_latency_ms"].is_null());
    assert!(serialized["requests"]["p99_latency_ms"].is_null());
}

#[test]
fn budget_requires_a_complete_valid_daemon_sample() {
    let mut metrics = crate::telemetry::MetricsStore::new().snapshot();
    assert_eq!(memory_budget(None), (0, 0.0));
    let limit = "core_memory_limit_bytes";
    let used = "core_memory_reserved_bytes";
    metrics.gauges.insert(limit.into(), 4096.0);
    assert_eq!(memory_budget(Some(&metrics)), (0, 0.0));
    for invalid in [-1.0, 0.5, 4097.0, f64::NAN, f64::INFINITY] {
        metrics.gauges.insert(used.into(), invalid);
        assert_eq!(memory_budget(Some(&metrics)), (0, 0.0));
    }
    metrics.gauges.insert(used.into(), 1024.0);
    let status = build_status(true, None, Some(metrics), None);
    assert_eq!(status.resources.memory_limit_bytes, 4096);
    assert_eq!(status.resources.memory_utilization_percent, 25.0);
}

#[test]
fn process_metrics_distinguish_missing_from_idle() {
    let mut metrics = crate::telemetry::MetricsStore::new().snapshot();
    let rss = "core_process_rss_bytes";
    let cpu = "core_process_cpu_percent";
    metrics
        .gauges
        .insert("core_memory_pool_used_bytes".into(), 42.0);
    for (bytes, pct) in [(0.0, -1.0), (0.5, 101.0), (f64::INFINITY, f64::NAN)] {
        metrics.gauges.insert(rss.into(), bytes);
        metrics.gauges.insert(cpu.into(), pct);
        let status = build_status(true, None, Some(metrics.clone()), None);
        assert!(!status.resources.process_rss_available);
        assert!(!status.resources.process_cpu_available);
        assert_eq!(status.resources.memory_rss_bytes, 0);
    }
    metrics.gauges.insert(rss.into(), 8192.0);
    metrics.gauges.insert(cpu.into(), 0.0);
    let status = build_status(true, None, Some(metrics), None);
    assert!(status.resources.process_rss_available);
    assert!(status.resources.process_cpu_available);
    assert_eq!(status.resources.memory_rss_bytes, 8192);
    assert_eq!(status.resources.cpu_utilization_percent, 0.0);
}

#[test]
fn slots_require_a_consistent_pair() {
    let mut metrics = crate::telemetry::MetricsStore::new().snapshot();
    let used = "core_admission_slots_used";
    let limit = "core_admission_slots_limit";
    metrics.gauges.insert(limit.into(), 2.0);
    for value in [None, Some(3.0), Some(0.5), Some(f64::NAN), Some(-1.0)] {
        if let Some(n) = value {
            metrics.gauges.insert(used.into(), n);
        }
        let status = build_status(true, None, Some(metrics.clone()), None);
        assert_eq!(status.resources.admission_slots_used, None);
        assert_eq!(status.resources.admission_slots_limit, None);
    }
    metrics.gauges.insert(used.into(), 0.0);
    let status = build_status(true, None, Some(metrics), None);
    assert_eq!(status.resources.admission_slots_used, Some(0));
    assert_eq!(status.resources.admission_slots_limit, Some(2));
}
