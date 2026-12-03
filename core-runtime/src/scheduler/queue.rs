//! Request queue management.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{Mutex, Notify};

use super::priority::{Priority, PriorityQueue};
use super::streaming_queue::StreamingQueuedRequest;
pub use typed::{TypedQueuedRequest, TypedResponseRx};

#[path = "typed_queue.rs"]
mod typed;

#[path = "structured_queue.rs"]
mod structured;
pub(super) use structured::StructuredQueuedRequest;
use crate::engine::inference::InferenceResult;
use crate::engine::InferenceParams;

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
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            config,
            notify: Arc::new(Notify::new()),
        }
    }

    /// Permanently seal this queue for shutdown. Taking the main queue lock
    /// is the linearization point shared with all three enqueue paths, so
    /// a producer racing shutdown either joins the pending drain or refuses.
    pub(crate) async fn close(&self) {
        let _queue = self.queue.lock().await;
        self.closed.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Enqueue a new request. Returns request ID and queue position.
    pub async fn enqueue(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
    ) -> Result<(u64, usize), QueueError> {
        self.enqueue_inner(model_id, prompt, params, priority, None, None)
            .await
    }

    /// Enqueue with a response channel. Returns (id, receiver).
    pub async fn enqueue_with_response(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
    ) -> Result<(u64, ResponseRx), QueueError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (id, _pos) = self
            .enqueue_inner(model_id, prompt, params, priority, Some(tx), None)
            .await?;
        Ok((id, rx))
    }

    /// Enqueue with a response channel and a caller-owned cancel flag. The
    /// caller sets the flag on cancel, disconnect, or its own deadline; the
    /// worker observes it before execution, between prefill chunks, and per
    /// generated token.
    pub async fn enqueue_controlled(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(u64, ResponseRx), QueueError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (id, _pos) = self
            .enqueue_inner(
                model_id,
                prompt,
                params,
                priority,
                Some(tx),
                Some(cancelled),
            )
            .await?;
        Ok((id, rx))
    }

    async fn enqueue_inner(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
        response_tx: Option<ResponseTx>,
        cancelled: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<(u64, usize), QueueError> {
        check_context(&prompt, self.config.max_context_tokens)?;
        // The queue also has direct non-IPC callers; never let an
        // unrepresentable deadline panic the worker or become unbounded.
        if params.timeout_ms.is_some_and(|ms| {
            ms == 0
                || ms > InferenceParams::MAX_TIMEOUT_MS
                || Instant::now()
                    .checked_add(std::time::Duration::from_millis(ms))
                    .is_none()
        }) {
            return Err(QueueError::InvalidTimeout);
        }

        let mut queue = self.queue.lock().await;
        if self.is_closed() {
            return Err(QueueError::ShuttingDown);
        }
        let streaming = self.streaming.lock().await;
        let typed = self.typed.lock().await;
        let total = queue.len() + streaming.len() + typed.len() + self.structured_len().await;
        drop((streaming, typed));
        if total >= self.config.max_pending {
            return Err(QueueError::QueueFull);
        }

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut request = QueuedRequest::with_tx(id, model_id, prompt, params, response_tx);
        if let Some(flag) = cancelled {
            request.cancelled = flag;
        }
        let position = queue.len();
        queue.push(request, priority);
        drop(queue);

        self.notify.notify_one();
        Ok((id, position))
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

    /// Wait for a notification then dequeue.
    /// Wait until there is work: a main-queue request, or `None` when a
    /// *streaming* request is pending (the worker services that queue first
    /// on its next iteration). Both queues share one `Notify`, so the
    /// streaming check is what turns a streaming wake-up into a return.
    pub async fn wait_and_dequeue(&self) -> Option<QueuedRequest> {
        loop {
            if self.is_closed() {
                return None;
            }
            if let Some(req) = self.dequeue().await {
                return Some(req);
            }
            if self.streaming_len().await > 0 || self.typed_len().await > 0 || self.structured_len().await > 0 {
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

    /// Convenience path for callers without an external cancellation owner.
    pub async fn enqueue_streaming(
        &self,
        model_id: String,
        prompt: String,
        config: crate::engine::InferenceConfig,
        token_sender: super::streaming_queue::TokenStreamTx,
    ) -> Result<u64, QueueError> {
        self.enqueue_streaming_controlled(
            model_id,
            prompt,
            config,
            token_sender,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
    }

    /// Enqueue a stream whose lifetime is controlled by its authenticated IPC
    /// connection. The same token reaches the GGUF generation loop.
    pub async fn enqueue_streaming_controlled(
        &self,
        model_id: String,
        prompt: String,
        config: crate::engine::InferenceConfig,
        token_sender: super::streaming_queue::TokenStreamTx,
        cancelled: tokio_util::sync::CancellationToken,
    ) -> Result<u64, QueueError> {
        check_context(&prompt, self.config.max_context_tokens)?;
        if config.timeout_ms == 0 || config.timeout_ms > InferenceParams::MAX_TIMEOUT_MS {
            return Err(QueueError::InvalidTimeout);
        }
        let deadline = Instant::now()
            .checked_add(std::time::Duration::from_millis(config.timeout_ms))
            .ok_or(QueueError::InvalidTimeout)?;

        let queue = self.queue.lock().await;
        if self.is_closed() {
            return Err(QueueError::ShuttingDown);
        }
        let mut streaming = self.streaming.lock().await;
        let typed = self.typed.lock().await;
        let pending = queue.len() + streaming.len() + typed.len() + self.structured_len().await;
        drop(typed);
        if pending >= self.config.max_pending {
            return Err(QueueError::QueueFull);
        }

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        streaming.push_back(StreamingQueuedRequest {
            id,
            model_id,
            prompt,
            config,
            enqueued_at: Instant::now(),
            deadline: Some(deadline),
            cancelled,
            token_sender,
        });
        drop(streaming);
        drop(queue);

        self.notify.notify_one();
        Ok(id)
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
    ShuttingDown,
    InvalidTimeout,
    ContextTooLarge { estimated_tokens: usize, max: usize },
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueFull => write!(f, "request queue is full"),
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
