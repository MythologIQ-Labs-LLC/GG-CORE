//! Admission-budget and GGUF phase fields of `gg-core status`, read from the daemon's
//! metrics snapshot (`telemetry::store_budget`). Split from `status.rs`.

use std::collections::BTreeMap;

use crate::telemetry::MetricsSnapshot;

const MAX_EXACT: f64 = 9_007_199_254_740_991.0;

// Preserve the legacy numeric schema. A zero limit means no complete budget
// sample. Never divide registry bytes (historically called RSS) by this limit.
pub(super) fn memory_budget(metrics: Option<&MetricsSnapshot>) -> (u64, f64) {
    let Some(gauges) = metrics.map(|m| &m.gauges) else {
        return (0, 0.0);
    };
    let (Some(&limit), Some(&used)) = (
        gauges.get("core_memory_limit_bytes"),
        gauges.get("core_memory_reserved_bytes"),
    ) else {
        return (0, 0.0);
    };
    if !(1.0..=MAX_EXACT).contains(&limit)
        || !(0.0..=limit).contains(&used)
        || limit.fract() != 0.0
        || used.fract() != 0.0
    {
        return (0, 0.0);
    }
    (limit as u64, used / limit * 100.0)
}

/// Admission slots in use and their limit. Both `None` unless the sample is
/// complete and consistent (integral, `0 <= used <= limit`, `limit >= 1`).
pub(super) fn admission_slots(metrics: Option<&MetricsSnapshot>) -> (Option<u64>, Option<u64>) {
    let gauges = match metrics {
        Some(m) => &m.gauges,
        None => return (None, None),
    };
    let (Some(&used), Some(&limit)) = (
        gauges.get("core_admission_slots_used"),
        gauges.get("core_admission_slots_limit"),
    ) else {
        return (None, None);
    };
    let integral = |v: f64| v.is_finite() && v.fract() == 0.0 && (0.0..=MAX_EXACT).contains(&v);
    if !integral(used) || !integral(limit) || limit < 1.0 || used > limit {
        return (None, None);
    }
    (Some(used as u64), Some(limit as u64))
}

const PHASE_KEYS: [&str; 8] = [
    "prefill_tokens_total",
    "prefix_reused_tokens_total",
    "prefill_ns_total",
    "prefill_kv_span_total",
    "prefill_context_positions_total",
    "prefill_kv_samples_total",
    "decode_commits_total",
    "decode_ns_total",
];

/// Cumulative native GGUF phase counters (`engine::gguf::phase_metrics`),
/// without the `core_gguf_` prefix. Empty when the daemon reports none.
pub(super) fn phase_totals(metrics: Option<&MetricsSnapshot>) -> BTreeMap<String, u64> {
    let Some(counters) = metrics.map(|m| &m.counters) else {
        return BTreeMap::new();
    };
    PHASE_KEYS
        .iter()
        .filter_map(|key| {
            let value = counters.get(&format!("core_gguf_{key}"))?;
            Some(((*key).to_owned(), *value))
        })
        .collect()
}

#[cfg(test)]
#[test]
fn phase_totals_keep_only_known_gguf_counters() {
    let mut snapshot = MetricsSnapshot {
        counters: Default::default(),
        gauges: Default::default(),
        histograms: Default::default(),
        bucketed_histograms: Default::default(),
    };
    for (name, value) in [
        ("core_gguf_prefill_tokens_total", 7),
        ("core_gguf_decode_ns_total", 9),
        ("core_gguf_unknown_total", 1),
        ("core_requests_total", 3),
    ] {
        snapshot.counters.insert(name.into(), value);
    }
    let totals = phase_totals(Some(&snapshot));
    assert_eq!(totals.len(), 2);
    assert_eq!(totals["prefill_tokens_total"], 7);
    assert_eq!(totals["decode_ns_total"], 9);
    assert!(phase_totals(None).is_empty());
}
