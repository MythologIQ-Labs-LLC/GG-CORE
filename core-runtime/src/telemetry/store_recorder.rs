//! Bridge from the `metrics` 0.24 facade into the IPC [`MetricsStore`] (#289).
//!
//! `record_request_success` and the other helpers emit through the `metrics`
//! macros, but nothing forwarded those calls to the store the status IPC
//! reads, so the daemon reported zero requests. This recorder keeps each
//! metric under its base name, summing every label set, which is the shape
//! `cli::status` reads. No exporter, socket or file is involved.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use metrics::{
    Counter, CounterFn, Gauge, GaugeFn, Histogram, HistogramFn, Key, KeyName, Metadata, Recorder,
    SharedString, Unit,
};

use super::store::MetricsStore;

/// Forwards metric operations to one [`MetricsStore`].
pub struct StoreRecorder {
    store: Arc<MetricsStore>,
}

impl StoreRecorder {
    pub fn new(store: Arc<MetricsStore>) -> Self {
        Self { store }
    }

    fn handle(&self, key: &Key) -> Arc<StoreHandle> {
        Arc::new(StoreHandle {
            name: key.name().to_string(),
            store: Arc::clone(&self.store),
            last: AtomicU64::new(0),
        })
    }
}

/// One registered metric. `last` holds a counter's last absolute value or a
/// gauge's current value (as f64 bits), so `absolute` and relative gauge
/// updates are exact per handle; the runtime's own helpers only increment
/// counters and set gauges, which are exact across handles.
struct StoreHandle {
    name: String,
    store: Arc<MetricsStore>,
    last: AtomicU64,
}

impl CounterFn for StoreHandle {
    fn increment(&self, value: u64) {
        self.store.increment_counter(&self.name, value);
    }
    fn absolute(&self, value: u64) {
        let previous = self.last.fetch_max(value, Ordering::Relaxed);
        if value > previous {
            self.store.increment_counter(&self.name, value - previous);
        }
    }
}

impl StoreHandle {
    fn adjust_gauge(&self, delta: f64) {
        let mut current = self.last.load(Ordering::Relaxed);
        let next = loop {
            let next = (f64::from_bits(current) + delta).to_bits();
            match self.last.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break next,
                Err(seen) => current = seen,
            }
        };
        self.store.set_gauge(&self.name, f64::from_bits(next));
    }
}

impl GaugeFn for StoreHandle {
    fn increment(&self, value: f64) {
        self.adjust_gauge(value);
    }
    fn decrement(&self, value: f64) {
        self.adjust_gauge(-value);
    }
    fn set(&self, value: f64) {
        self.last.store(value.to_bits(), Ordering::Relaxed);
        self.store.set_gauge(&self.name, value);
    }
}

impl HistogramFn for StoreHandle {
    fn record(&self, value: f64) {
        self.store.record_histogram(&self.name, value);
    }
}

impl Recorder for StoreRecorder {
    fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
        Counter::from_arc(self.handle(key))
    }
    fn register_gauge(&self, key: &Key, _: &Metadata<'_>) -> Gauge {
        Gauge::from_arc(self.handle(key))
    }
    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        Histogram::from_arc(self.handle(key))
    }
}

/// Make `store` the process-wide metrics sink for a daemon. Returns false,
/// changing nothing, when another recorder is already installed (an
/// embedding host owns the process recorder).
pub fn install_store_recorder(store: &Arc<MetricsStore>) -> bool {
    let installed = metrics::set_global_recorder(StoreRecorder::new(Arc::clone(store))).is_ok();
    if installed {
        super::metrics::init_metrics();
    }
    installed
}

#[cfg(test)]
#[path = "store_recorder_tests.rs"]
mod tests;
