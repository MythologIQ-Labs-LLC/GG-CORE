//! Admission-budget gauges sampled into a metrics snapshot at request time
//! (split from `store.rs`, Section 4 Razor).

use super::{MetricsSnapshot, MetricsStore};

impl MetricsSnapshot {
    /// Sample shared resident + working reservations at request time.
    /// These are accounting values, not OS RSS or GPU allocation statistics.
    pub(crate) fn record_budget(&mut self, limits: &crate::memory::ResourceLimits) {
        self.gauges.insert(
            "core_admission_slots_used".into(),
            limits.current_concurrent() as f64,
        );
        self.gauges.insert(
            "core_admission_slots_limit".into(),
            limits.max_concurrent() as f64,
        );
        self.gauges.insert(
            "core_memory_limit_bytes".into(),
            limits.max_total_memory() as f64,
        );
        self.gauges.insert(
            "core_memory_reserved_bytes".into(),
            limits.current_memory() as f64,
        );
    }
}

#[cfg(test)]
#[test]
fn budget_snapshot_tracks_acquire_and_drop() {
    let limits = crate::memory::ResourceLimits::new(crate::memory::ResourceLimitsConfig {
        max_memory_per_call: 512,
        max_total_memory: 1024,
        max_concurrent: 1,
    });
    let store = MetricsStore::new();
    let mut snapshot = store.snapshot();
    let resident = limits.reserve_resident(128).unwrap();
    let guard = limits.try_acquire(256).unwrap();
    snapshot.record_budget(&limits);
    assert_eq!(snapshot.gauges["core_memory_limit_bytes"], 1024.0);
    assert_eq!(snapshot.gauges["core_memory_reserved_bytes"], 384.0);
    assert_eq!(snapshot.gauges["core_admission_slots_used"], 1.0);
    assert_eq!(snapshot.gauges["core_admission_slots_limit"], 1.0);
    drop(guard);
    snapshot.record_budget(&limits);
    assert_eq!(snapshot.gauges["core_admission_slots_used"], 0.0);
    assert_eq!(snapshot.gauges["core_memory_reserved_bytes"], 128.0);
    drop(resident);
    snapshot.record_budget(&limits);
    assert_eq!(snapshot.gauges["core_memory_reserved_bytes"], 0.0);
}
