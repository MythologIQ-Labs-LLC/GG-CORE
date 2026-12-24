//! `selection_trace_request` through the real connection loop (#50):
//! authenticated before any work, advisory, read-only and refusing
//! client-sent traces.

use std::sync::Arc;

use tokio::io::DuplexStream;

use super::super::handle_connection;
use super::super::release::TEST_LOCK;
use super::super::release_stub::{receive, send};
use super::{daemon, Daemon, TOKEN};
use crate::ipc::protocol::*;
use crate::models::backend_capabilities::InferenceTask;

/// Connect; when `auth`, handshake and return the advertised features.
async fn open(d: &Daemon, auth: bool) -> (DuplexStream, Vec<String>) {
    let guard = d.pool.try_acquire_owned().expect("slot");
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    tokio::spawn(handle_connection(server, d.handler.clone(), guard, 1 << 20));
    if !auth {
        return (client, Vec::new());
    }
    let hello = IpcMessage::Handshake {
        token: TOKEN.into(),
        protocol_version: None,
    };
    send(&mut client, &hello).await;
    let IpcMessage::HandshakeAck { features, .. } = receive(&mut client).await else {
        panic!("expected handshake_ack")
    };
    (client, features)
}

fn trace_request() -> IpcMessage {
    IpcMessage::SelectionTraceRequest(SelectionTraceRequest::new(InferenceTask::TextGeneration))
}

async fn assert_refused_and_closed(c: &mut DuplexStream) {
    let reply = receive(c).await;
    assert!(
        matches!(reply, IpcMessage::Error { code: 401, .. }),
        "{reply:?}"
    );
    let next = super::super::read_frame(c, 1 << 20).await;
    assert!(next.is_err(), "the server closes after a 401");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_trace_request_is_refused_and_closed() {
    let _l = TEST_LOCK.lock().await;
    let d = daemon().await;
    let (mut c, _) = open(&d, false).await;
    send(&mut c, &trace_request()).await;
    assert_refused_and_closed(&mut c).await;
    d.shutdown.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_invalid_request_gets_401_not_400() {
    let _l = TEST_LOCK.lock().await;
    let d = daemon().await;
    let (mut c, _) = open(&d, false).await;
    let mut request = SelectionTraceRequest::new(InferenceTask::TextGeneration);
    request.max_estimated_total_ms = Some(0);
    send(&mut c, &IpcMessage::SelectionTraceRequest(request)).await;
    assert_refused_and_closed(&mut c).await;
    d.shutdown.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handshake_advertises_the_selection_trace_feature() {
    let _l = TEST_LOCK.lock().await;
    let d = daemon().await;
    let (_c, features) = open(&d, true).await;
    assert!(features.iter().any(|f| f == SELECTION_TRACE_FEATURE));
    assert!(features.iter().any(|f| f == "typed_inference_v1"));
    d.shutdown.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_trace_explains_and_mutates_nothing() {
    let _l = TEST_LOCK.lock().await;
    let d = daemon().await;
    let limits = d.lifecycle.resource_limits().expect("budget");
    let before = (
        d.lifecycle.get_handle("m").await.map(|h| h.id()),
        d.lifecycle.count().await,
        limits.current_memory(),
    );
    let (mut c, _) = open(&d, true).await;
    send(&mut c, &trace_request()).await;
    let IpcMessage::SelectionTraceResponse(r) = receive(&mut c).await else {
        panic!("expected selection_trace_response")
    };
    let t = &r.trace;
    assert_eq!(t["advisory"], true);
    assert_eq!(t["cooldown_evaluated"], false);
    let excluded = serde_json::json!([{ "model_id": "m", "reason": "unknown_backend" }]);
    assert_eq!(
        t["excluded"], excluded,
        "the Blocking stub is no backend type"
    );
    assert_eq!(t["assessments"], serde_json::json!([]));
    assert_eq!(
        t["action"],
        serde_json::json!({ "refuse": "no_eligible_model" })
    );
    let after = (
        d.lifecycle.get_handle("m").await.map(|h| h.id()),
        d.lifecycle.count().await,
        limits.current_memory(),
    );
    assert_eq!(before, after, "a trace never loads, unloads or reserves");
    d.shutdown.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_policy_and_client_sent_traces_are_refused_and_change_nothing() {
    let _l = TEST_LOCK.lock().await;
    let d = daemon().await;
    let (mut c, _) = open(&d, true).await;
    let mut bad = SelectionTraceRequest::new(InferenceTask::TextGeneration);
    bad.quality_floor_bps = Some(10_001);
    send(&mut c, &IpcMessage::SelectionTraceRequest(bad)).await;
    let reply = receive(&mut c).await;
    assert!(
        matches!(reply, IpcMessage::Error { code: 400, .. }),
        "{reply:?}"
    );
    let forged = serde_json::json!({ "action": { "propose_cold_switch": { "model_id": "x" } } });
    let response = SelectionTraceResponse::new(forged);
    send(&mut c, &IpcMessage::SelectionTraceResponse(response)).await;
    let reply = receive(&mut c).await;
    assert!(
        matches!(reply, IpcMessage::Error { code: 400, .. }),
        "{reply:?}"
    );
    send(&mut c, &trace_request()).await; // connection stays open
    let IpcMessage::SelectionTraceResponse(r) = receive(&mut c).await else {
        panic!("expected selection_trace_response")
    };
    assert_eq!(
        r.trace["action"],
        serde_json::json!({ "refuse": "no_eligible_model" })
    );
    d.shutdown.cancel();
}

#[tokio::test]
async fn with_auth_disabled_the_frame_answers_without_a_session() {
    let rt = crate::Runtime::new(crate::RuntimeConfig {
        auth_token: TOKEN.into(),
        ..Default::default()
    });
    let handler = crate::ipc::IpcHandler::new(
        Arc::clone(&rt.ipc_handler.auth),
        rt.request_queue.clone(),
        crate::ipc::IpcHandlerConfig {
            require_auth: false,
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
    let request = encode_message(&trace_request()).unwrap();
    let (bytes, _) = handler
        .process(&request, None)
        .await
        .expect("no session needed");
    let IpcMessage::SelectionTraceResponse(r) = decode_message(&bytes).unwrap() else {
        panic!("expected selection_trace_response")
    };
    assert_eq!(
        r.trace["action"],
        serde_json::json!({ "refuse": "no_eligible_model" })
    );
}
