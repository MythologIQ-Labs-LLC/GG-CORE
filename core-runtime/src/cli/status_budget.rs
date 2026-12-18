//! Admission-budget fields of `gg-core status`, read from the daemon's
//! metrics snapshot (`telemetry::store_budget`). Split from `status.rs`.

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
