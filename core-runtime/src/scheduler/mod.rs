//! Request scheduling module for CORE Runtime.
//!
//! Manages request queuing, prioritization, batching, continuous batching,
//! deduplication, and thread pool configuration.

mod batch;
pub mod continuous;
mod dedup;
mod pool;
mod priority;
mod queue;
#[cfg(test)]
mod queue_scope_tests;
#[cfg(test)]
mod queue_tests;
mod queued_request;
pub mod streaming_queue;
pub mod thread_pool;
pub mod thread_pool_types;
pub mod worker;
pub(crate) mod worker_ingress;
mod worker_pool;
pub(crate) mod worker_streaming;
mod worker_structured;
pub(crate) mod worker_typed;
#[cfg(test)]
mod worker_typed_tests;

pub use batch::{BatchConfig, BatchProcessor, RequestBatch};
pub use continuous::{
    BatchSlot, ContinuousBatcher, PendingRequest, RequestId, RequestPhase, StepResult,
};
pub use dedup::{CachedOutput, DedupResult, OutputCache, OutputCacheConfig};
pub use pool::ThreadPoolConfig;
pub use priority::{Priority, PriorityQueue};
pub(crate) use queue::QueuePressure;
pub use queue::{QueueError, QueuedRequest, RequestQueue, RequestQueueConfig, ResponseRx};
pub use queue::{TypedQueuedRequest, TypedResponseRx};
pub use streaming_queue::StreamingQueuedRequest;
pub use thread_pool::{
    TaskPriority, ThreadPool, ThreadPoolConfig as TunableThreadPoolConfig, ThreadPoolStats,
};
pub use worker::{spawn_worker, spawn_worker_with_registry};
