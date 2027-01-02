//! Telemetry module for CORE Runtime.
//!
//! Provides structured logging, distributed tracing, and metrics collection.
//! All output is file-based or via existing IPC - no network dependencies.

pub mod buckets;
pub mod load_phase;
mod logging;
mod metrics;
#[cfg(feature = "gguf")]
pub(crate) mod native_request_trace;
pub mod omp_policy;
pub mod prometheus;
pub mod security_log;
pub mod span_export;
mod spans;
pub mod stop_trace;
mod store;
mod store_budget;
mod store_recorder;

pub use buckets::{BucketedHistogram, BucketedHistogramSnapshot};
pub use logging::{init_logging, LogConfig, LogError, LogFormat};
pub use metrics::{
    init_metrics, record_admission_rejection, record_memory_pool, record_model_switch_latency,
    record_output_sanitize, record_queue_depth, record_request_failure, record_request_success,
    record_security_scan, record_speculative_cycle,
};
pub use prometheus::{encode_bucketed_histogram, encode_prometheus};
pub use security_log::{log_security_event, SecurityEvent, SecuritySeverity};
pub use span_export::{ExportableSpan, SpanAttributeValue, SpanCollector, SpanStatus};
pub use spans::{RequestSpan, SpanExt};
pub use store::{HistogramSummary, MetricsSnapshot, MetricsStore};
pub use store_recorder::{install_store_recorder, StoreRecorder};
