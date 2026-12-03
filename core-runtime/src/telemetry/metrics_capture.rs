//! Capturing `metrics` 0.24 recorder used by `metrics_tests`.
//!
//! Implements the 0.24 `Recorder` trait shape (`register_*` take `&Metadata`,
//! `describe_*` take `KeyName` + `SharedString`) and records every handle
//! operation as a `(kind, name, sorted labels, value)` event.

use std::sync::{Arc, Mutex};

use metrics::{
    Counter, CounterFn, Gauge, GaugeFn, Histogram, HistogramFn, Key, KeyName, Metadata, Recorder,
    SharedString, Unit,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Counter,
    Gauge,
    Histogram,
}

pub(super) type Labels = Vec<(String, String)>;

/// (kind, metric name, sorted labels, recorded value)
pub(super) type Event = (Kind, String, Labels, f64);

type Sink = Arc<Mutex<Vec<Event>>>;

struct Handle {
    kind: Kind,
    name: String,
    labels: Labels,
    sink: Sink,
}

impl Handle {
    fn push(&self, value: f64) {
        let event = (self.kind, self.name.clone(), self.labels.clone(), value);
        self.sink.lock().unwrap().push(event);
    }
}

impl CounterFn for Handle {
    fn increment(&self, value: u64) {
        self.push(value as f64);
    }
    fn absolute(&self, value: u64) {
        self.push(value as f64);
    }
}

impl GaugeFn for Handle {
    fn increment(&self, value: f64) {
        self.push(value);
    }
    fn decrement(&self, value: f64) {
        self.push(-value);
    }
    fn set(&self, value: f64) {
        self.push(value);
    }
}

impl HistogramFn for Handle {
    fn record(&self, value: f64) {
        self.push(value);
    }
}

#[derive(Default)]
pub(super) struct Capture {
    pub(super) described: Mutex<Vec<(Kind, String)>>,
    events: Sink,
}

impl Capture {
    fn handle(&self, kind: Kind, key: &Key) -> Arc<Handle> {
        let mut labels: Labels = key
            .labels()
            .map(|l| (l.key().to_string(), l.value().to_string()))
            .collect();
        labels.sort();
        Arc::new(Handle {
            kind,
            name: key.name().to_string(),
            labels,
            sink: Arc::clone(&self.events),
        })
    }

    fn describe(&self, kind: Kind, key: KeyName, description: SharedString) {
        assert!(
            !description.is_empty(),
            "{} lacks a description",
            key.as_str()
        );
        let entry = (kind, key.as_str().to_string());
        self.described.lock().unwrap().push(entry);
    }

    pub(super) fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }
}

impl Recorder for Capture {
    fn describe_counter(&self, key: KeyName, _: Option<Unit>, description: SharedString) {
        self.describe(Kind::Counter, key, description);
    }
    fn describe_gauge(&self, key: KeyName, _: Option<Unit>, description: SharedString) {
        self.describe(Kind::Gauge, key, description);
    }
    fn describe_histogram(&self, key: KeyName, _: Option<Unit>, description: SharedString) {
        self.describe(Kind::Histogram, key, description);
    }
    fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
        Counter::from_arc(self.handle(Kind::Counter, key))
    }
    fn register_gauge(&self, key: &Key, _: &Metadata<'_>) -> Gauge {
        Gauge::from_arc(self.handle(Kind::Gauge, key))
    }
    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        Histogram::from_arc(self.handle(Kind::Histogram, key))
    }
}

pub(super) fn ev(kind: Kind, name: &str, labels: &[(&str, &str)], value: f64) -> Event {
    let labels = labels.iter().map(|(k, v)| (k.to_string(), v.to_string()));
    (kind, name.to_string(), labels.collect(), value)
}

pub(super) fn capture(f: impl FnOnce()) -> Vec<Event> {
    let rec = Capture::default();
    metrics::with_local_recorder(&rec, f);
    rec.events()
}
