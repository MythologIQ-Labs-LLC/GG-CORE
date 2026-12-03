//! Structured unary requests share the global bounded scheduler queue.
//! Lock order for enqueues: main -> streaming -> typed -> structured.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use super::{check_context, QueueError, QueuedRequest, RequestQueue, ResponseRx};
use crate::engine::{structured::StructuredContract, InferenceInput, InferenceParams};

pub(in crate::scheduler) struct StructuredQueuedRequest {
    pub(in crate::scheduler) request: QueuedRequest,
    pub(in crate::scheduler) contract: StructuredContract,
}

impl RequestQueue {
    /// Provisional local scheduler interface, not an authentication boundary.
    /// Production transport must authenticate before calling it. The worker
    /// refuses execution when security or resource limits are not attached.
    pub async fn enqueue_structured_controlled(
        &self,
        model_id: String,
        prompt: String,
        params: InferenceParams,
        contract: StructuredContract,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(u64, ResponseRx), String> {
        params.validate().map_err(|e| e.to_string())?;
        if params.stream || params.timeout_ms.is_none() || params.max_tokens > 4096 {
            return Err("structured requests require unary execution, a deadline and at most 4096 output tokens".into());
        }
        InferenceInput::Text(prompt.clone())
            .validate()
            .map_err(|e| e.to_string())?;
        check_context(&prompt, self.config.max_context_tokens).map_err(|e| e.to_string())?;
        let main = self.queue.lock().await;
        if self.is_closed() {
            return Err(QueueError::ShuttingDown.to_string());
        }
        let stream = self.streaming.lock().await;
        let typed = self.typed.lock().await;
        let mut structured = self.structured.lock().await;
        if main.len() + stream.len() + typed.len() + structured.len() >= self.config.max_pending {
            return Err(QueueError::QueueFull.to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut request = QueuedRequest::with_tx(id, model_id, prompt, params, Some(tx));
        request.cancelled = cancelled;
        structured.push_back(StructuredQueuedRequest { request, contract });
        drop((structured, typed, stream, main));
        self.notify.notify_one();
        Ok((id, rx))
    }

    pub(in crate::scheduler) async fn dequeue_structured(&self) -> Option<StructuredQueuedRequest> {
        self.structured.lock().await.pop_front()
    }

    pub(in crate::scheduler) async fn structured_len(&self) -> usize {
        self.structured.lock().await.len()
    }

    pub(super) async fn cancel_structured(&self, id: u64) -> bool {
        let queue = self.structured.lock().await;
        if let Some(work) = queue.iter().find(|work| work.request.id == id) {
            work.request.cancel();
            return true;
        }
        false
    }
}
