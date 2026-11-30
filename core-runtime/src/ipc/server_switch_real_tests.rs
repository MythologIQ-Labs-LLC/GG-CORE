//! WS2: readiness after cold switches, proved with real inference through
//! the real authenticated connection loop, a production worker and the
//! daemon's restored switch journal (not only registration):
//! - GGUF -> ONNX, then an authenticated typed embedding of the right shape;
//! - ONNX -> GGUF, then an authenticated text generation;
//! - GGUF -> broken ONNX (rolled back), then an authenticated generation on
//!   the restored source.
//!
//! Fixtures: `models/transition_real_fixtures.rs`; a missing one prints
//! `NOT RUN: <reason>` (or panics under the `GG_CORE_REQUIRE_*` flags).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::DuplexStream;

use super::super::handle_connection;
use super::super::release::TEST_LOCK;
use super::super::release_stub::{receive, send};
use crate::engine::gguf::test_fixture;
use crate::engine::InferenceParams;
use crate::ipc::connections::{ConnectionConfig, ConnectionPool};
use crate::ipc::protocol::*;
use crate::ipc::protocol_typed::TypedResult;
use crate::memory::ResourceLimitsConfig;
use crate::models::transition::real_fixtures::{staged, BROKEN, GGUF, ONNX, ONNX_DIM};
use crate::{Runtime, RuntimeConfig};

const TOKEN: &str = "ws2-real-switch-readiness-token";
const TEST: &str = "real_switches_serve_authenticated_typed_and_generation_inference";

struct Daemon {
    handler: Arc<crate::ipc::IpcHandler>,
    pool: Arc<ConnectionPool>,
    shutdown: tokio_util::sync::CancellationToken,
}

/// A daemon on `base`: journal restored as at startup, one real worker.
fn daemon(base: &Path) -> Daemon {
    let runtime = Runtime::new(RuntimeConfig {
        base_path: base.to_path_buf(),
        auth_token: TOKEN.into(),
        resource_limits: ResourceLimitsConfig {
            max_memory_per_call: 1 << 30,
            max_total_memory: 6 << 30,
            max_concurrent: 1,
        },
        ..Default::default()
    });
    runtime.restore_switch_journal();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let _worker = crate::scheduler::spawn_worker_with_registry(
        runtime.request_queue.clone(),
        runtime.inference_engine.clone(),
        Some(runtime.model_lifecycle.clone()),
        Some(runtime.model_registry.clone()),
        Some(runtime.resource_limits.clone()),
        Some(runtime.security.clone()),
        shutdown.clone(),
    );
    Daemon {
        handler: Arc::new(runtime.ipc_handler),
        pool: Arc::new(ConnectionPool::new(ConnectionConfig { max_connections: 2 })),
        shutdown,
    }
}

/// One authenticated session for the whole scenario.
async fn connect(d: &Daemon) -> DuplexStream {
    let guard = d.pool.try_acquire_owned().expect("connection slot");
    let (mut client, server) = tokio::io::duplex(1 << 20);
    tokio::spawn(handle_connection(server, d.handler.clone(), guard, 1 << 20));
    let token = TOKEN.to_string();
    let hello = IpcMessage::Handshake {
        token,
        protocol_version: None,
    };
    send(&mut client, &hello).await;
    let ack = receive(&mut client).await;
    assert!(matches!(ack, IpcMessage::HandshakeAck { .. }), "{ack:?}");
    client
}

/// The GGUF source, loaded over IPC (operator path: source recorded).
async fn load_source(c: &mut DuplexStream) -> u64 {
    let json = format!(r#"{{"type":"model_load_request","path":"{GGUF}","model_id":"a"}}"#);
    send(c, &decode_message(json.as_bytes()).expect("load request")).await;
    match receive(c).await {
        IpcMessage::ModelLoadResponse(r) if r.success => r.handle_id.expect("handle"),
        other => panic!("GGUF source load failed: {other:?}"),
    }
}

fn status_of(message: IpcMessage) -> ModelSwitchStatusResponse {
    match message {
        IpcMessage::ModelSwitchResponse(s) | IpcMessage::ModelSwitchStatusResponse(s) => s,
        other => panic!("unexpected switch reply: {other:?}"),
    }
}

/// Start a switch, then poll it on the same session until it is terminal.
async fn switch(
    c: &mut DuplexStream,
    n: u64,
    (from, handle): (&str, u64),
    (to_path, to): (&str, &str),
) -> ModelSwitchStatusResponse {
    let op = format!("{n:064x}");
    let req = ModelSwitchRequest::new(
        op.clone(),
        from.into(),
        handle,
        to_path.into(),
        to.into(),
        60_000,
    );
    send(c, &IpcMessage::ModelSwitchRequest(req)).await;
    let mut status = status_of(receive(c).await);
    for _ in 0..1200 {
        if status.phase != ModelSwitchPhase::Running {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        let lookup = ModelSwitchStatusRequest::new(op.clone());
        send(c, &IpcMessage::ModelSwitchStatusRequest(lookup)).await;
        status = status_of(receive(c).await);
    }
    panic!("switch {op} still running after 300 s");
}

/// An authenticated typed embedding from `model`, of the fixture's shape.
async fn embed_ready(c: &mut DuplexStream, id: u64, model: &str) {
    let json = format!(
        r#"{{"type":"typed_inference_request","request_id":{id},"model_id":"{model}","task":"embedding","input":{{"text":"hello world"}}}}"#
    );
    send(c, &decode_message(json.as_bytes()).expect("typed request")).await;
    let IpcMessage::TypedInferenceResponse(r) = receive(c).await else {
        panic!("expected a typed inference response");
    };
    let Some(TypedResult::Embedding(e)) = r.result else {
        panic!("embedding expected; error {:?}", r.error);
    };
    assert_eq!((e.dimensions, e.vector.len()), (ONNX_DIM, ONNX_DIM));
    assert!(e.vector.iter().all(|v| v.is_finite()));
    // Golden first dimension from scripts/gen_onnx_fixture.py ("hello world").
    assert!((e.vector[0] - 0.316_566_5).abs() < 1e-5, "{:?}", e.vector);
}

/// An authenticated greedy generation from `model` that produced tokens.
async fn generate_ready(c: &mut DuplexStream, id: u64, model: &str) {
    let parameters = InferenceParams {
        max_tokens: 8,
        temperature: 0.0,
        top_k: 1,
        timeout_ms: Some(120_000),
        ..Default::default()
    };
    let request = InferenceRequest {
        request_id: RequestId(id),
        model_id: model.into(),
        prompt: "The three primary colors of light are".into(),
        parameters,
    };
    send(c, &IpcMessage::InferenceRequest(request)).await;
    let IpcMessage::InferenceResponse(r) = receive(c).await else {
        panic!("expected an inference response");
    };
    assert!(r.error.is_none() && r.tokens_generated > 0, "{r:?}");
}

async fn readiness(base: &Path) {
    let _ipc_serial = TEST_LOCK.lock().await;
    let d = daemon(base);
    let mut c = connect(&d).await;
    let a = load_source(&mut c).await;

    let to_onnx = switch(&mut c, 1, ("a", a), (ONNX, "e")).await;
    assert_eq!(
        to_onnx.phase,
        ModelSwitchPhase::LoadedUnverified,
        "{to_onnx:?}"
    );
    assert_eq!(to_onnx.to_backend.as_deref(), Some("onnx"));
    embed_ready(&mut c, 10, "e").await;

    let e = to_onnx.to_handle.expect("ONNX handle");
    let to_gguf = switch(&mut c, 2, ("e", e), (GGUF, "a")).await;
    assert_eq!(
        to_gguf.phase,
        ModelSwitchPhase::LoadedUnverified,
        "{to_gguf:?}"
    );
    assert_eq!(to_gguf.to_backend.as_deref(), Some("gguf"));
    generate_ready(&mut c, 11, "a").await;

    let a2 = to_gguf.to_handle.expect("GGUF handle");
    let failed = switch(&mut c, 3, ("a", a2), (BROKEN, "x")).await;
    assert_eq!(
        failed.phase,
        ModelSwitchPhase::RolledBackUnverified,
        "{failed:?}"
    );
    generate_ready(&mut c, 12, "a").await;
    d.shutdown.cancel();
}

/// The std serial guard is held by this synchronous test, never across an
/// `.await` (clippy `await_holding_lock`); the async scenario runs inside.
#[test]
fn real_switches_serve_authenticated_typed_and_generation_inference() {
    let _serial = test_fixture::serial();
    let Some(staged) = staged(TEST) else {
        return;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(readiness(&staged.base));
}
