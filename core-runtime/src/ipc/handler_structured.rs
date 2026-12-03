//! Structured requests use the same queue, connection cancellation and
//! shutdown coordinator. Only a complete secured worker result is emitted.

use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::handler_control::CancelOnDrop;
use super::{classify_worker_error, IpcHandler};
use crate::ipc::protocol::{InferenceErrorCode, RequestId};
use crate::ipc::protocol_structured::{StructuredInferenceRequest, StructuredInferenceResponse};
use crate::scheduler::ResponseRx;

impl IpcHandler {
    pub(crate) async fn handle_structured_controlled(
        &self,
        request: StructuredInferenceRequest,
        cancel: CancellationToken,
    ) -> StructuredInferenceResponse {
        let id = request.request_id;
        let fail = |message, code| StructuredInferenceResponse::error(id, message, code);
        let Some(_guard) = self.shutdown.track() else {
            return fail("Server is shutting down", InferenceErrorCode::ShuttingDown);
        };
        if !cfg!(feature = "gguf") {
            return fail(
                "native structured GGUF support is not compiled",
                InferenceErrorCode::UnsupportedTask,
            );
        }
        let start = tokio::time::Instant::now();
        let (params, contract) = match request.validate() {
            Ok(value) => value,
            Err(message) => return fail(message, InferenceErrorCode::InputInvalid),
        };
        let Some(deadline) =
            start.checked_add(Duration::from_millis(request.parameters.timeout_ms))
        else {
            return fail(
                "unsupported request deadline",
                InferenceErrorCode::InputInvalid,
            );
        };
        let max_tokens = params.max_tokens;
        let flag = Arc::new(AtomicBool::new(false));
        let _stop_on_drop = CancelOnDrop(Arc::clone(&flag));
        let cancelled = || fail("Request cancelled", InferenceErrorCode::Cancelled);
        let expired = || {
            fail(
                "Structured request deadline exceeded",
                InferenceErrorCode::DeadlineExceeded,
            )
        };
        // Bound queue-lock acquisition as well as waiting for execution.
        let enqueued = tokio::select! {
            biased;
            () = cancel.cancelled() => return cancelled(),
            () = tokio::time::sleep_until(deadline) => return expired(),
            value = self.queue.enqueue_structured_controlled(
                request.model_id, request.prompt, params, contract, Arc::clone(&flag)
            ) => value,
        };
        let (_, rx) = match enqueued {
            Ok(value) => value,
            Err(message) => {
                let code = match message.as_str() {
                    "request queue is shutting down" => InferenceErrorCode::ShuttingDown,
                    "request queue is full" => InferenceErrorCode::AdmissionRejected,
                    _ => InferenceErrorCode::InputInvalid,
                };
                return fail("structured request enqueue refused", code);
            }
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => cancelled(),
            () = tokio::time::sleep_until(deadline) => expired(),
            outcome = rx => {
                if cancel.is_cancelled() {
                    cancelled()
                } else if tokio::time::Instant::now() >= deadline {
                    expired()
                } else {
                    worker_outcome(id, max_tokens, outcome)
                }
            },
        }
    }
}

fn worker_outcome(
    id: RequestId,
    max_tokens: usize,
    outcome: <ResponseRx as std::future::Future>::Output,
) -> StructuredInferenceResponse {
    match outcome {
        Ok(Ok(result)) if result.finished && result.tokens_generated <= max_tokens => {
            StructuredInferenceResponse::complete(id, result.output, result.tokens_generated)
        }
        Ok(Err(message)) => {
            let code = match message.as_str() {
                "Inference failed: structured working memory admission refused" => {
                    InferenceErrorCode::AdmissionRejected
                }
                "Invalid parameters: structured inference requires a native GGUF model" => {
                    InferenceErrorCode::UnsupportedTask
                }
                _ => classify_worker_error(&message),
            };
            StructuredInferenceResponse::error(id, "structured execution refused", code)
        }
        _ => StructuredInferenceResponse::error(
            id,
            "structured worker did not return a complete result",
            InferenceErrorCode::ExecutionFailed,
        ),
    }
}
