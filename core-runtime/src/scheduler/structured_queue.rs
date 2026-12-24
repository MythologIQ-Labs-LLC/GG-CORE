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
        if !crate::engine::structured::unary_params_ok(&params) {
            return Err("structured requests require unary execution, a deadline and at most 4096 output tokens".into());
        }
        InferenceInput::Text(prompt.clone())
            .validate()
            .map_err(|e| e.to_string())?;
        check_context(&prompt, self.config.max_context_tokens).map_err(|e| e.to_string())?;
        let _admission = self.adaptive_admission().map_err(|e| e.to_string())?;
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

    /// Dequeue the oldest structured request, skipping cancelled/expired
    /// work like `dequeue`: each skipped caller receives an explicit failure
    /// and no inference starts for it.
    pub(in crate::scheduler) async fn dequeue_structured(&self) -> Option<StructuredQueuedRequest> {
        let mut queue = self.structured.lock().await;
        loop {
            let work = queue.pop_front()?;
            if work.request.is_cancelled() || work.request.is_expired() {
                work.request.reject_unexecuted();
                continue;
            }
            return Some(work);
        }
    }

    pub(in crate::scheduler) async fn structured_len(&self) -> usize {
        self.structured.lock().await.len()
    }

    /// Test probe for connection-level tests outside the scheduler: queued
    /// structured work whose caller-owned stop flag is still clear.
    #[cfg(all(test, feature = "gguf"))]
    pub(crate) async fn structured_live_len(&self) -> usize {
        let queue = self.structured.lock().await;
        queue.iter().filter(|w| !w.request.is_cancelled()).count()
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

#[cfg(test)]
#[path = "structured_queue_tests.rs"]
mod tests;
