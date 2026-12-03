//! `structured_inference_request` through the real connection loop (#315):
//! a validated session is mandatory (401 then close, even with legacy auth
//! relaxed), duplicate active IDs get 409, and cancel, disconnect and the
//! wall-clock deadline stop pending work. No worker runs, so admitted work
//! stays queued until its caller stops it.

use super::{handle_connection, read_frame};
use crate::ipc::conn_writer::write_framed as write_frame;
use crate::ipc::connections::{ConnectionConfig, ConnectionPool};
use crate::ipc::protocol::{
    decode_message, encode_message, InferenceErrorCode, IpcMessage, RequestId,
};
use crate::ipc::protocol_structured::{
    StructuredInferenceRequest, StructuredOutcome, StructuredParameters,
    STRUCTURED_INFERENCE_FEATURE, TOOL_INTENT_FEATURE,
};
use crate::ipc::{HandlerError, IpcHandler, IpcHandlerConfig};
use crate::scheduler::RequestQueue;
use crate::{Runtime, RuntimeConfig};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::DuplexStream;

const TOKEN: &str = "structured-connection-integration-test-secret";
const SCHEMA: &str = r#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

/// The runtime is returned so it outlives the connection under test.
fn daemon(require_auth: bool) -> (Runtime, Arc<IpcHandler>, Arc<RequestQueue>) {
    let rt = Runtime::new(RuntimeConfig {
        auth_token: TOKEN.into(),
        ..Default::default()
    });
    let handler = IpcHandler::new(
        Arc::clone(&rt.ipc_handler.auth),
        rt.request_queue.clone(),
        IpcHandlerConfig {
            require_auth,
            ..Default::default()
        },
        rt.shutdown.clone(),
        rt.health.clone(),
        rt.model_registry.clone(),
        rt.metrics_store.clone(),
        Arc::clone(&rt.inference_engine),
        Arc::clone(&rt.model_lifecycle),
        Arc::clone(&rt.model_loader),
    );
    let queue = Arc::clone(&rt.request_queue);
    (rt, Arc::new(handler), queue)
}

fn connect(handler: Arc<IpcHandler>) -> (DuplexStream, tokio::task::JoinHandle<()>) {
    let pool = Arc::new(ConnectionPool::new(ConnectionConfig { max_connections: 2 }));
    let guard = pool.try_acquire_owned().expect("slot available");
    let (client, server) = tokio::io::duplex(64 * 1024);
    let task = tokio::spawn(handle_connection(server, handler, guard, 1 << 20));
    (client, task)
}

async fn send(client: &mut DuplexStream, message: IpcMessage) {
    let data = encode_message(&message).expect("encode IPC");
    write_frame(client, &data).await.expect("send IPC");
}

async fn receive(client: &mut DuplexStream) -> IpcMessage {
    let bytes = tokio::time::timeout(Duration::from_secs(3), read_frame(client, 1 << 20))
        .await
        .expect("IPC response deadline")
        .expect("read response");
    decode_message(&bytes).expect("decode response")
}

async fn authenticate(client: &mut DuplexStream) -> Vec<String> {
    let token = TOKEN.to_string();
    let hello = IpcMessage::Handshake {
        token,
        protocol_version: None,
    };
    send(client, hello).await;
    match receive(client).await {
        IpcMessage::HandshakeAck { features, .. } => features,
        other => panic!("expected handshake_ack, got {other:?}"),
    }
}

fn structured(id: u64, timeout_ms: u64) -> IpcMessage {
    IpcMessage::StructuredInferenceRequest(StructuredInferenceRequest {
        request_id: RequestId(id),
        model_id: "waiting-model".into(),
        prompt: "Reply with a JSON object".into(),
        schema_json: SCHEMA.into(),
        parameters: StructuredParameters {
            max_tokens: 16,
            temperature: 0.7,
            top_p: 0.9,
            top_k: 40,
            timeout_ms,
        },
    })
}

fn refused_with(message: IpcMessage, id: u64, code: InferenceErrorCode) -> bool {
    match message {
        IpcMessage::StructuredInferenceResponse(r) => {
            r.request_id.0 == id
                && matches!(r.outcome, StructuredOutcome::Refused { error_code, .. } if error_code == code)
        }
        _ => false,
    }
}

#[tokio::test]
async fn no_session_is_refused_and_closed_even_when_legacy_auth_is_relaxed() {
    for require_auth in [false, true] {
        let (_rt, handler, _queue) = daemon(require_auth);
        let request = encode_message(&structured(2, 1000)).unwrap();
        // The direct `process` path refuses too, before any validation.
        let direct = handler.process(&request, None).await;
        assert!(matches!(direct, Err(HandlerError::NotAuthenticated)));
        let (mut client, task) = connect(handler);
        send(&mut client, structured(1, 1000)).await;
        let reply = receive(&mut client).await;
        assert!(
            matches!(reply, IpcMessage::Error { code: 401, .. }),
            "{reply:?}"
        );
        let next = read_frame(&mut client, 1 << 20).await;
        assert!(next.is_err(), "the server closes after a 401");
        task.await.expect("connection task");
    }
}

#[tokio::test]
async fn handshake_advertises_structured_features_only_with_gguf() {
    let (_rt, handler, _queue) = daemon(true);
    let (mut client, task) = connect(handler);
    let features = authenticate(&mut client).await;
    for feature in [STRUCTURED_INFERENCE_FEATURE, TOOL_INTENT_FEATURE] {
        assert_eq!(
            features.iter().any(|f| f == feature),
            cfg!(feature = "gguf")
        );
    }
    drop(client);
    task.await.expect("connection task");
}

#[cfg(not(feature = "gguf"))]
#[tokio::test]
async fn without_gguf_an_authenticated_request_is_refused_as_unsupported() {
    let (_rt, handler, _queue) = daemon(true);
    let (mut client, task) = connect(handler);
    authenticate(&mut client).await;
    send(&mut client, structured(3, 1000)).await;
    let reply = receive(&mut client).await;
    assert!(refused_with(reply, 3, InferenceErrorCode::UnsupportedTask));
    drop(client);
    task.await.expect("connection task");
}

#[cfg(feature = "gguf")]
#[path = "server_structured_gguf_tests.rs"]
mod gguf;
