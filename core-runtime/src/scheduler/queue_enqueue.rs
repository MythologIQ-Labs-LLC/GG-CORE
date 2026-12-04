//! Enqueue methods for the shared request queue, preserving the existing lock order.
use std::sync::{atomic::Ordering, Arc};
use std::time::Instant;

use super::{
    check_context, InferenceParams, Priority, QueueError, QueuedRequest, RequestQueue, ResponseRx,
    ResponseTx, StreamingQueuedRequest,
};
use crate::engine::ReuseScope;

impl RequestQueue {
    /// Enqueue a new request. Returns request ID and queue position.
    pub async fn enqueue(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
    ) -> Result<(u64, usize), QueueError> {
        self.enqueue_inner(model_id, prompt, params, priority, None, None, None)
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
            .enqueue_inner(model_id, prompt, params, priority, Some(tx), None, None)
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
        self.enqueue_controlled_scoped(model_id, prompt, params, priority, cancelled, None)
            .await
    }

    /// [`Self::enqueue_controlled`] carrying the caller's prefix-reuse
    /// scope to the worker (`None`: no reuse).
    pub async fn enqueue_controlled_scoped(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
        scope: Option<ReuseScope>,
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
                scope,
            )
            .await?;
        Ok((id, rx))
    }

    #[allow(clippy::too_many_arguments)]
    async fn enqueue_inner(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        priority: Priority,
        response_tx: Option<ResponseTx>,
        cancelled: Option<Arc<std::sync::atomic::AtomicBool>>,
        scope: Option<ReuseScope>,
    ) -> Result<(u64, usize), QueueError> {
        check_context(&prompt, self.config.max_context_tokens)?;
        if params.timeout_ms.is_some_and(timeout_invalid) {
            return Err(QueueError::InvalidTimeout);
        }

        let _admission = self.adaptive_admission()?;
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
        request.reuse_scope = scope;
        let position = queue.len();
        queue.push(request, priority);
        drop(queue);

        self.notify.notify_one();
        Ok((id, position))
    }

    /// Convenience path for callers without an external cancellation owner.
    pub async fn enqueue_streaming(
        &self,
        model_id: String,
        prompt: String,
        config: crate::engine::InferenceConfig,
        token_sender: crate::scheduler::streaming_queue::TokenStreamTx,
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
        token_sender: crate::scheduler::streaming_queue::TokenStreamTx,
        cancelled: tokio_util::sync::CancellationToken,
    ) -> Result<u64, QueueError> {
        let (sender, cancel) = (token_sender, cancelled);
        self.enqueue_streaming_scoped(model_id, prompt, config, sender, cancel, None)
            .await
    }

    /// [`Self::enqueue_streaming_controlled`] carrying the session's
    /// prefix-reuse scope to the worker (`None`: no reuse).
    pub async fn enqueue_streaming_scoped(
        &self,
        model_id: String,
        prompt: String,
        config: crate::engine::InferenceConfig,
        token_sender: crate::scheduler::streaming_queue::TokenStreamTx,
        cancelled: tokio_util::sync::CancellationToken,
        scope: Option<ReuseScope>,
    ) -> Result<u64, QueueError> {
        check_context(&prompt, self.config.max_context_tokens)?;
        let deadline = stream_deadline(config.timeout_ms)?;
        let _admission = self.adaptive_admission()?;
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
            reuse_scope: scope,
        });
        drop(streaming);
        drop(queue);
        self.notify.notify_one();
        Ok(id)
    }
}

/// The queue also has direct non-IPC callers; never let an unrepresentable
/// deadline panic the worker or become unbounded.
fn timeout_invalid(ms: u64) -> bool {
    ms == 0
        || ms > InferenceParams::MAX_TIMEOUT_MS
        || Instant::now()
            .checked_add(std::time::Duration::from_millis(ms))
            .is_none()
}

/// Absolute deadline of a stream; a stream always has one.
fn stream_deadline(timeout_ms: u64) -> Result<Instant, QueueError> {
    if timeout_ms == 0 || timeout_ms > InferenceParams::MAX_TIMEOUT_MS {
        return Err(QueueError::InvalidTimeout);
    }
    Instant::now()
        .checked_add(std::time::Duration::from_millis(timeout_ms))
        .ok_or(QueueError::InvalidTimeout)
}
