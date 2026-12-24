//! Request queue management.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, Notify};

use super::priority::{Priority, PriorityQueue};
use super::streaming_queue::StreamingQueuedRequest;
pub use typed::{TypedQueuedRequest, TypedResponseRx};

#[path = "typed_queue.rs"]
mod typed;

#[path = "queue_enqueue.rs"]
mod enqueue;

#[path = "queue_pressure.rs"]
mod pressure;
pub(crate) use pressure::QueuePressure;

#[path = "queue_switch.rs"]
mod switch;

#[path = "structured_queue.rs"]
mod structured;
use crate::engine::inference::InferenceResult;
use crate::engine::InferenceParams;
pub(super) use structured::StructuredQueuedRequest;

pub use super::queued_request::{QueuedRequest, ResponseTx};

/// Receiver half for awaiting inference results.
pub type ResponseRx = tokio::sync::oneshot::Receiver<Result<InferenceResult, String>>;

/// Conservative bytes-per-token estimate for tier-1 context check.
const BYTES_PER_TOKEN_ESTIMATE: usize = 4;

/// Configuration for request queue.
#[derive(Debug, Clone)]
pub struct RequestQueueConfig {
    pub max_pending: usize,
    /// Maximum context length in tokens. Used for tier-1 heuristic
    /// rejection at enqueue time (prompt_bytes / 4 > max_context).
    pub max_context_tokens: usize,
}

impl Default for RequestQueueConfig {
    fn default() -> Self {
        Self {
            max_pending: 256,
            max_context_tokens: 4096,
        }
    }
}

/// Thread-safe request queue with priority support.
pub struct RequestQueue {
    queue: Arc<Mutex<PriorityQueue<QueuedRequest>>>,
    streaming: Arc<Mutex<VecDeque<StreamingQueuedRequest>>>,
    typed: Arc<Mutex<VecDeque<TypedQueuedRequest>>>,
    structured: Mutex<VecDeque<StructuredQueuedRequest>>,
    adaptive_gate: Arc<tokio::sync::RwLock<()>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    config: RequestQueueConfig,
    notify: Arc<Notify>,
}

impl RequestQueue {
    pub fn new(config: RequestQueueConfig) -> Self {
        Self {
            queue: Arc::new(Mutex::new(PriorityQueue::new())),
            streaming: Arc::new(Mutex::new(VecDeque::new())),
            typed: Arc::new(Mutex::new(VecDeque::new())),
            structured: Mutex::new(VecDeque::new()),
            adaptive_gate: Arc::new(tokio::sync::RwLock::new(())),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            config,
            notify: Arc::new(Notify::new()),
        }
    }

    /// Permanently seal this queue for shutdown. Taking the main queue lock
    /// is the linearization point shared with every enqueue path (main,
    /// streaming, typed and structured), so a producer racing shutdown either
    /// joins the pending drain or refuses.
    pub(crate) async fn close(&self) {
        let _queue = self.queue.lock().await;
        self.closed.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Cancel a pending request by ID. Returns true if found.
    pub async fn cancel(&self, request_id: u64) -> bool {
        let queue = self.queue.lock().await;
        for request in queue.iter() {
            if request.id == request_id {
                request.cancel();
                return true;
            }
        }
        self.cancel_structured(request_id).await
    }

    /// Dequeue the highest priority request, skipping cancelled/expired.
    pub async fn dequeue(&self) -> Option<QueuedRequest> {
        let mut queue = self.queue.lock().await;
        loop {
            let request = queue.pop()?;
            if request.is_cancelled() || request.is_expired() {
                request.reject_unexecuted();
                continue;
            }
            return Some(request);
        }
    }

    /// Wait until there is work: a main-queue request, or `None` when a
    /// streaming, typed or structured request is pending (the worker services
    /// those lanes on its next rotation). All lanes share one `Notify`, so the
    /// lane checks turn such a wake-up into a return.
    pub async fn wait_and_dequeue(&self) -> Option<QueuedRequest> {
        loop {
            if self.is_closed() {
                return None;
            }
            if let Some(req) = self.dequeue().await {
                return Some(req);
            }
            if self.streaming_len().await > 0
                || self.typed_len().await > 0
                || self.structured_len().await > 0
            {
                return None;
            }
            self.notify.notified().await;
        }
    }

    /// Wake the worker (used during shutdown).
    pub fn wake(&self) {
        self.notify.notify_one();
    }

    /// Current queue length.
    pub async fn len(&self) -> usize {
        self.queue.lock().await.len()
    }

    /// Check if queue is empty.
    pub async fn is_empty(&self) -> bool {
        self.queue.lock().await.is_empty()
    }

    /// Dequeue streaming work, including cancelled or expired requests.
    /// The worker must send a terminal error before discarding such a
    /// request; silently skipping it leaves IPC clients waiting forever.
    pub async fn dequeue_streaming(&self) -> Option<StreamingQueuedRequest> {
        self.streaming.lock().await.pop_front()
    }

    /// Current number of queued streaming requests.
    pub async fn streaming_len(&self) -> usize {
        self.streaming.lock().await.len()
    }
}

fn check_context(prompt: &str, max: usize) -> Result<(), QueueError> {
    let estimated = prompt.len() / BYTES_PER_TOKEN_ESTIMATE;
    if estimated > max {
        return Err(QueueError::ContextTooLarge {
            estimated_tokens: estimated,
            max,
        });
    }
    Ok(())
}

#[derive(Debug)]
pub enum QueueError {
    QueueFull,
    AdaptiveSwitching,
    ShuttingDown,
    InvalidTimeout,
    ContextTooLarge { estimated_tokens: usize, max: usize },
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueFull => write!(f, "request queue is full"),
            Self::AdaptiveSwitching => {
                write!(f, "adaptive model switch in progress; retry admission")
            }
            Self::ShuttingDown => write!(f, "request queue is shutting down"),
            Self::InvalidTimeout => write!(f, "invalid streaming timeout"),
            Self::ContextTooLarge {
                estimated_tokens,
                max,
            } => {
                write!(
                    f,
                    "prompt too large: ~{estimated_tokens} tokens (max {max})"
                )
            }
        }
    }
}

impl std::error::Error for QueueError {}
