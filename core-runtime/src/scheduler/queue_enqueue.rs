//! Enqueue methods for the shared request queue, preserving the existing lock order.
use std::sync::{Arc, atomic::Ordering};
use std::time::Instant;

use super::{
    check_context, InferenceParams, Priority, QueueError, QueuedRequest, RequestQueue,
    ResponseRx, ResponseTx, StreamingQueuedRequest,
};

impl RequestQueue {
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

}
