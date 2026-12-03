//! Admission and spawning of queued, cancellable requests on a connection.
//! Shared by text generation, typed and structured inference so all enforce
//! the same fail-closed auth (401, then close), duplicate-ID (409) and
//! cancel rules.

use std::sync::Arc;

use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::{encode_message, register_request, ActiveRequests};
use crate::engine::ReuseScope;
use crate::ipc::auth::SessionToken;
use crate::ipc::conn_writer::ConnWriter;
use crate::ipc::handler::IpcHandler;
use crate::ipc::protocol::{InferenceErrorCode, InferenceRequest, IpcMessage};
use crate::ipc::protocol_structured::{StructuredInferenceRequest, StructuredInferenceResponse};
use crate::ipc::protocol_typed::{TypedInferenceRequest, TypedInferenceResponse};

const UNAUTHENTICATED: &str = r#"{"type":"error","code":401,"message":"Not authenticated"}"#;

/// What the connection loop does after admitting a request.
pub(super) enum Admission {
    Run(CancellationToken),
    Continue,
    Close,
}

/// Admit one queued request kind and run it beside the reader. Returns
/// `false` when the connection must close (401 already written).
pub(super) async fn admit_and_spawn<W: AsyncWriteExt + Unpin + Send + 'static>(
    handler: &Arc<IpcHandler>,
    session: Option<&SessionToken>,
    writer: &Arc<ConnWriter<W>>,
    active: &ActiveRequests,
    message: IpcMessage,
) -> bool {
    let (id, structured) = match &message {
        IpcMessage::InferenceRequest(r) => (r.request_id.0, false),
        IpcMessage::TypedInferenceRequest(r) => (r.request_id.0, false),
        IpcMessage::StructuredInferenceRequest(r) => (r.request_id.0, true),
        _ => return true,
    };
    let admission = if structured {
        admit_structured(handler, session, writer, active, id).await
    } else {
        admit(handler, session, writer, active, id).await
    };
    let cancel = match admission {
        Admission::Run(cancel) => cancel,
        Admission::Continue => return true,
        Admission::Close => return false,
    };
    let (h, w, a) = (Arc::clone(handler), Arc::clone(writer), Arc::clone(active));
    match message {
        IpcMessage::InferenceRequest(r) => {
            // Typed and structured requests carry no scope (no reuse).
            let scope = crate::ipc::reuse_scope::optional_scope(session);
            spawn_inference(h, w, a, r, cancel, scope);
        }
        IpcMessage::TypedInferenceRequest(r) => spawn_typed(h, w, a, r, cancel),
        IpcMessage::StructuredInferenceRequest(r) => spawn_structured(h, w, a, r, cancel),
        _ => {}
    }
    true
}

pub(super) async fn admit<W: AsyncWriteExt + Unpin>(
    handler: &IpcHandler,
    session: Option<&SessionToken>,
    writer: &Arc<ConnWriter<W>>,
    active: &ActiveRequests,
    request_id: u64,
) -> Admission {
    if handler.require_auth(session).await.is_err() {
        let _ = writer.write_frame(UNAUTHENTICATED.as_bytes()).await;
        return Admission::Close;
    }
    match register_request(active, request_id).await {
        Some(cancel) => Admission::Run(cancel),
        None => {
            let err = r#"{"type":"error","code":409,"message":"Duplicate active request ID"}"#;
            let _ = writer.write_frame(err.as_bytes()).await;
            Admission::Continue
        }
    }
}

/// Structured execution always requires a validated connection session,
/// including in embedded configurations that relax legacy request auth.
pub(super) async fn admit_structured<W: AsyncWriteExt + Unpin>(
    handler: &IpcHandler,
    session: Option<&SessionToken>,
    writer: &Arc<ConnWriter<W>>,
    active: &ActiveRequests,
    id: u64,
) -> Admission {
    let valid = match session {
        Some(token) => handler.auth.validate(token).await.is_ok(),
        None => false,
    };
    if !valid {
        let _ = writer.write_frame(UNAUTHENTICATED.as_bytes()).await;
        return Admission::Close;
    }
    admit(handler, session, writer, active, id).await
}

/// Run one non-streaming request under its cancel token and the session's
/// reuse scope, and write its single response frame. The ID is released
/// before the write: a cancel arriving after completion correctly reports
/// `cancelled: false`.
fn spawn_inference<W: AsyncWriteExt + Unpin + Send + 'static>(
    handler: Arc<IpcHandler>,
    writer: Arc<ConnWriter<W>>,
    active: ActiveRequests,
    request: InferenceRequest,
    cancel: CancellationToken,
    scope: Option<ReuseScope>,
) {
    tokio::spawn(async move {
        let id = request.request_id.0;
        let response = handler
            .handle_inference_scoped(request, cancel, scope)
            .await;
        active.lock().await.remove(&id);
        if let Ok(bytes) = encode_message(&IpcMessage::InferenceResponse(response)) {
            let _ = writer.write_frame(&bytes).await;
        }
    });
}

/// Encode a response, or the fallback refusal if it cannot be encoded.
fn encode_or(message: IpcMessage, fallback: impl FnOnce() -> IpcMessage) -> Option<Vec<u8>> {
    encode_message(&message)
        .or_else(|_| encode_message(&fallback()))
        .ok()
}

/// Run one typed request beside the reader and write its response frame.
/// The ID is released before the write, as for generation.
pub(super) fn spawn_typed<W: AsyncWriteExt + Unpin + Send + 'static>(
    handler: Arc<IpcHandler>,
    writer: Arc<ConnWriter<W>>,
    active: ActiveRequests,
    request: TypedInferenceRequest,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let id = request.request_id;
        let response = handler.handle_typed_controlled(request, cancel).await;
        active.lock().await.remove(&id.0);
        let fallback = || {
            let message = "typed response could not be encoded".to_string();
            let refusal =
                TypedInferenceResponse::error(id, message, InferenceErrorCode::ExecutionFailed);
            IpcMessage::TypedInferenceResponse(refusal)
        };
        if let Some(bytes) = encode_or(IpcMessage::TypedInferenceResponse(response), fallback) {
            let _ = writer.write_frame(&bytes).await;
        }
    });
}

/// Run one structured request beside the reader; same ID/write order.
pub(super) fn spawn_structured<W: AsyncWriteExt + Unpin + Send + 'static>(
    handler: Arc<IpcHandler>,
    writer: Arc<ConnWriter<W>>,
    active: ActiveRequests,
    request: StructuredInferenceRequest,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let id = request.request_id;
        let response = handler.handle_structured_controlled(request, cancel).await;
        active.lock().await.remove(&id.0);
        let fallback = || {
            let message = "structured response could not be encoded";
            let refusal = StructuredInferenceResponse::error(
                id,
                message,
                InferenceErrorCode::ExecutionFailed,
            );
            IpcMessage::StructuredInferenceResponse(refusal)
        };
        let message = IpcMessage::StructuredInferenceResponse(response);
        if let Some(bytes) = encode_or(message, fallback) {
            let _ = writer.write_frame(&bytes).await;
        }
    });
}
