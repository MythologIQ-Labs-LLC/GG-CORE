//! Regression tests for the `metrics` 0.24 facade migration.
//!
//! A capturing `Recorder` (0.24 trait shape: `register_*` take `&Metadata`,
//! `describe_*` take `KeyName` + `SharedString`) is installed with
//! `with_local_recorder`, so these tests never touch the process-global
//! recorder. They pin metric names, kinds, label keys/values and recorded
//! values so a facade upgrade cannot silently rename or re-shape a series.

#[path = "metrics_capture.rs"]
mod metrics_capture;

use metrics_capture::{capture, ev, Capture, Kind};

use super::*;

/// The exact series described at startup before the 0.24 bump.
const DESCRIBED: &[(Kind, &str)] = &[
    (Kind::Counter, "core_requests_total"),
    (Kind::Counter, "core_requests_success"),
    (Kind::Counter, "core_requests_failed"),
    (Kind::Histogram, "core_inference_latency_ms"),
    (Kind::Histogram, "core_tokenization_latency_ms"),
    (Kind::Counter, "core_tokens_input_total"),
    (Kind::Counter, "core_tokens_output_total"),
    (Kind::Gauge, "core_memory_pool_used_bytes"),
    (Kind::Gauge, "core_queue_depth"),
    (Kind::Gauge, "core_active_sessions"),
    (Kind::Gauge, "core_arena_used_bytes"),
    (Kind::Counter, "core_arena_resets_total"),
    (Kind::Counter, "core_speculative_drafts_total"),
    (Kind::Counter, "core_speculative_accepted_tokens"),
    (Kind::Counter, "core_speculative_rejected_tokens"),
    (Kind::Counter, "core_admission_rejections_total"),
    (Kind::Histogram, "core_model_switch_latency_seconds"),
    (Kind::Histogram, "core_security_scan_latency_us"),
    (Kind::Counter, "core_security_detections_total"),
    (Kind::Counter, "core_security_rejections_total"),
    (Kind::Histogram, "core_sanitize_latency_us"),
    (Kind::Counter, "core_pii_redactions_total"),
];

#[test]
fn init_metrics_describes_every_series_with_stable_name_and_kind() {
    let rec = Capture::default();
    metrics::with_local_recorder(&rec, init_metrics);
    let got = rec.described.lock().unwrap().clone();
    let want: Vec<(Kind, String)> = DESCRIBED.iter().map(|(k, n)| (*k, n.to_string())).collect();
    assert_eq!(got, want);
}

#[test]
fn request_success_records_counters_and_latency_with_model_label() {
    let m = [("model", "m1")];
    let got = capture(|| record_request_success("m1", 42, 7));
    let want = vec![
        ev(Kind::Counter, "core_requests_total", &m, 1.0),
        ev(Kind::Counter, "core_requests_success", &m, 1.0),
        ev(Kind::Counter, "core_tokens_output_total", &m, 7.0),
        ev(Kind::Histogram, "core_inference_latency_ms", &m, 42.0),
    ];
    assert_eq!(got, want);
}

#[test]
fn request_failure_and_admission_rejection_keep_label_keys() {
    let got = capture(|| {
        record_request_failure("m1", "timeout");
        record_admission_rejection("m1", "memory");
    });
    let m = [("model", "m1")];
    let want = vec![
        ev(Kind::Counter, "core_requests_total", &m, 1.0),
        ev(
            Kind::Counter,
            "core_requests_failed",
            &[("error", "timeout"), ("model", "m1")],
            1.0,
        ),
        ev(Kind::Counter, "core_requests_total", &m, 1.0),
        ev(
            Kind::Counter,
            "core_admission_rejections_total",
            &[("model", "m1"), ("reason", "memory")],
            1.0,
        ),
    ];
    assert_eq!(got, want);
}

#[test]
fn gauges_and_switch_latency_record_raw_values() {
    let got = capture(|| {
        record_memory_pool(4096);
        record_queue_depth(3);
        record_model_switch_latency("m2", 0.25);
    });
    let want = vec![
        ev(Kind::Gauge, "core_memory_pool_used_bytes", &[], 4096.0),
        ev(Kind::Gauge, "core_queue_depth", &[], 3.0),
        ev(
            Kind::Histogram,
            "core_model_switch_latency_seconds",
            &[("model", "m2")],
            0.25,
        ),
    ];
    assert_eq!(got, want);
}

#[test]
fn security_scan_only_counts_detections_and_blocks_when_present() {
    let m = [("model", "m1")];
    let clean = capture(|| record_security_scan("m1", 9, 0, false));
    assert_eq!(
        clean,
        vec![ev(
            Kind::Histogram,
            "core_security_scan_latency_us",
            &m,
            9.0
        )]
    );
    let blocked = capture(|| record_security_scan("m1", 11, 80, true));
    let reason = [("model", "m1"), ("reason", "prompt_injection")];
    let want = vec![
        ev(Kind::Histogram, "core_security_scan_latency_us", &m, 11.0),
        ev(Kind::Counter, "core_security_detections_total", &m, 1.0),
        ev(
            Kind::Counter,
            "core_security_rejections_total",
            &reason,
            1.0,
        ),
    ];
    assert_eq!(blocked, want);
}

#[test]
fn sanitize_and_speculative_cycle_preserve_increments() {
    let m = [("model", "m1")];
    let none = capture(|| record_output_sanitize("m1", 5, 0));
    assert_eq!(
        none,
        vec![ev(Kind::Histogram, "core_sanitize_latency_us", &m, 5.0)]
    );
    let got = capture(|| {
        record_output_sanitize("m1", 6, 2);
        record_speculative_cycle(3, 1);
    });
    let want = vec![
        ev(Kind::Histogram, "core_sanitize_latency_us", &m, 6.0),
        ev(Kind::Counter, "core_pii_redactions_total", &m, 2.0),
        ev(Kind::Counter, "core_speculative_drafts_total", &[], 1.0),
        ev(Kind::Counter, "core_speculative_accepted_tokens", &[], 3.0),
        ev(Kind::Counter, "core_speculative_rejected_tokens", &[], 1.0),
    ];
    assert_eq!(got, want);
}
