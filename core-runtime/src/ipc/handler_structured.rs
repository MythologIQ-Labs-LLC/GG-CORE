//! Structured requests use the same queue, connection cancellation and
//! shutdown coordinator. Only a complete secured worker result is emitted.

use std::future::Future;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::handler_control::CancelOnDrop;
use super::{classify_worker_error, HandlerError, IpcHandler};
use crate::engine::{structured::StructuredContract, InferenceParams};
use crate::ipc::auth::SessionToken;
use crate::ipc::protocol::{InferenceErrorCode, IpcMessage, RequestId};
use crate::ipc::protocol_structured::{StructuredInferenceRequest, StructuredInferenceResponse};
use crate::scheduler::{QueueError, ResponseRx};

type Response = StructuredInferenceResponse;

impl IpcHandler {
    /// Direct (`process`) path for the queued typed and structured kinds.
    /// Connection servers route both beside the reader instead (cancellable).
    /// Structured always requires a validated session, even when legacy
    /// request auth is relaxed; typed follows `require_auth`.
    pub(super) async fn handle_queued_direct(
        &self,
        message: IpcMessage,
        session: Option<&SessionToken>,
    ) -> Result<IpcMessage, HandlerError> {
        let cancel = CancellationToken::new();
        match message {
            IpcMessage::TypedInferenceRequest(request) => {
                self.require_auth(session).await?;
                let response = self.handle_typed_controlled(request, cancel).await;
                Ok(IpcMessage::TypedInferenceResponse(response))
            }
            IpcMessage::StructuredInferenceRequest(request) => {
                let session = session.ok_or(HandlerError::NotAuthenticated)?;
                self.auth.validate(session).await?;
                let response = self.handle_structured_controlled(request, cancel).await;
                Ok(IpcMessage::StructuredInferenceResponse(response))
            }
            _ => Ok(IpcMessage::Error {
                code: 400,
                message: "Unexpected message type".into(),
            }),
        }
    }

    pub(crate) async fn handle_structured_controlled(
        &self,
        request: StructuredInferenceRequest,
        cancel: CancellationToken,
    ) -> Response {
        let id = request.request_id;
        let Some(_guard) = self.shutdown.track() else {
            return refuse(
                id,
                "Server is shutting down",
                InferenceErrorCode::ShuttingDown,
            );
        };
        let (params, contract, deadline) = match prepare(&request) {
            Ok(value) => value,
            Err(refused) => return refused,
        };
        let stop = Stop {
            id,
            cancel: &cancel,
            deadline,
        };
        self.enqueue_and_wait(request, params, contract, &stop)
            .await
    }

    /// Enqueue under the caller's stop conditions, then await the worker.
    /// Dropping this future raises the request's stop flag.
    async fn enqueue_and_wait(
        &self,
        request: StructuredInferenceRequest,
        params: InferenceParams,
        contract: StructuredContract,
        stop: &Stop<'_>,
    ) -> Response {
        let (id, max_tokens) = (request.request_id, params.max_tokens);
        let flag = Arc::new(AtomicBool::new(false));
        let _stop_on_drop = CancelOnDrop(Arc::clone(&flag));
        // Bound queue-lock acquisition as well as waiting for execution.
        let enqueue = self.queue.enqueue_structured_controlled(
            request.model_id,
            request.prompt,
            params,
            contract,
            flag,
        );
        let rx = match stop.race(enqueue).await {
            Ok(Ok((_, rx))) => rx,
            Ok(Err(message)) => return enqueue_refused(id, &message),
            Err(stopped) => return stopped,
        };
        match stop.race(rx).await {
            Ok(outcome) => stop
                .after_wait()
                .unwrap_or_else(|| worker_outcome(id, max_tokens, outcome)),
            Err(stopped) => stopped,
        }
    }
}

/// Queue-free admission: compiled support, request validation and an
/// absolute deadline measured from arrival.
fn prepare(
    request: &StructuredInferenceRequest,
) -> Result<(InferenceParams, StructuredContract, Instant), Response> {
    let id = request.request_id;
    if !cfg!(feature = "gguf") {
        let message = "native structured GGUF support is not compiled";
        return Err(refuse(id, message, InferenceErrorCode::UnsupportedTask));
    }
    let start = Instant::now();
    let (params, contract) = request
        .validate()
        .map_err(|message| refuse(id, message, InferenceErrorCode::InputInvalid))?;
    let timeout = Duration::from_millis(request.parameters.timeout_ms);
    let deadline = start.checked_add(timeout).ok_or_else(|| {
        refuse(
            id,
            "unsupported request deadline",
            InferenceErrorCode::InputInvalid,
        )
    })?;
    Ok((params, contract, deadline))
}

/// The caller's stop conditions: connection cancel and the request deadline.
struct Stop<'a> {
    id: RequestId,
    cancel: &'a CancellationToken,
    deadline: Instant,
}

impl Stop<'_> {
    /// Race `work` against cancellation and the deadline, biased to stop.
    async fn race<T>(&self, work: impl Future<Output = T>) -> Result<T, Response> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(self.cancelled()),
            () = tokio::time::sleep_until(self.deadline) => Err(self.expired()),
            value = work => Ok(value),
        }
    }

    /// A stop observed as the worker answered still wins over its result.
    fn after_wait(&self) -> Option<Response> {
        if self.cancel.is_cancelled() {
            Some(self.cancelled())
        } else if Instant::now() >= self.deadline {
            Some(self.expired())
        } else {
            None
        }
    }

    fn cancelled(&self) -> Response {
        refuse(self.id, "Request cancelled", InferenceErrorCode::Cancelled)
    }

    fn expired(&self) -> Response {
        let message = "Structured request deadline exceeded";
        refuse(self.id, message, InferenceErrorCode::DeadlineExceeded)
    }
}

fn refuse(id: RequestId, message: &str, code: InferenceErrorCode) -> Response {
    StructuredInferenceResponse::error(id, message, code)
}

fn enqueue_refused(id: RequestId, message: &str) -> Response {
    let code = if message == QueueError::ShuttingDown.to_string() {
        InferenceErrorCode::ShuttingDown
    } else if message == QueueError::QueueFull.to_string()
        || message == QueueError::AdaptiveSwitching.to_string()
    {
        InferenceErrorCode::AdmissionRejected
    } else {
        InferenceErrorCode::InputInvalid
    };
    refuse(id, "structured request enqueue refused", code)
}

fn worker_outcome(
    id: RequestId,
    max_tokens: usize,
    outcome: <ResponseRx as Future>::Output,
) -> Response {
    match outcome {
        Ok(Ok(result)) if result.finished && result.tokens_generated <= max_tokens => {
            StructuredInferenceResponse::complete(id, result.output, result.tokens_generated)
        }
        Ok(Err(message)) if message == crate::engine::structured::TOKEN_LIMIT => refuse(
            id,
            crate::engine::structured::TOKEN_LIMIT,
            InferenceErrorCode::ExecutionFailed,
        ),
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
            refuse(id, "structured execution refused", code)
        }
        _ => refuse(
            id,
            "structured worker did not return a complete result",
            InferenceErrorCode::ExecutionFailed,
        ),
    }
}

#[cfg(test)]
#[path = "handler_structured_tests.rs"]
mod tests;
