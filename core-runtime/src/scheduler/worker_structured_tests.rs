//! Structured worker admission and shutdown (#315), model-free: refusal
//! without security or resource limits, stop-before-native, and a shutdown
//! drain that answers queued structured callers without starting inference.

use super::*;
use crate::engine::structured::StructuredContract;
use crate::engine::InferenceParams;
use crate::memory::ResourceLimitsConfig;
use crate::scheduler::queue::{RequestQueue, RequestQueueConfig};
use crate::scheduler::{QueueError, QueuedRequest, ResponseRx};
use crate::security::SecurityConfig;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SCHEMA: &[u8] = br#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

fn params() -> InferenceParams {
    InferenceParams {
        timeout_ms: Some(60_000),
        ..Default::default()
    }
}

fn queued(id: u64) -> (StructuredQueuedRequest, ResponseRx) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let request = QueuedRequest::with_tx(id, "absent".into(), "hello".into(), params(), Some(tx));
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    (StructuredQueuedRequest { request, contract }, rx)
}

fn ctx(limits: bool, security: bool) -> WorkerCtx {
    let pipeline = || Arc::new(SecurityPipeline::from_config(&SecurityConfig::default()));
    WorkerCtx {
        engine: Arc::new(InferenceEngine::new(4096)),
        lifecycle: None,
        registry: None,
        limits: limits.then(|| ResourceLimits::new(ResourceLimitsConfig::default())),
        security: security.then(pipeline),
    }
}

#[tokio::test]
async fn worker_refuses_without_security_or_resource_limits() {
    for (limits, security) in [(false, false), (true, false), (false, true)] {
        let (work, rx) = queued(1);
        execute(&ctx(limits, security), work).await;
        let error = rx.await.expect("explicit terminal").unwrap_err();
        assert!(
            error.contains("requires security and resource admission"),
            "limits={limits} security={security}: {error}"
        );
    }
}

#[tokio::test]
async fn a_stopped_request_never_reaches_native_admission() {
    let (work, rx) = queued(2);
    work.request.cancel();
    execute(&ctx(true, true), work).await;
    let error = rx.await.expect("explicit terminal").unwrap_err();
    assert!(error.to_lowercase().contains("cancel"), "{error}");
}

#[tokio::test]
async fn a_request_without_a_response_channel_is_dropped_silently() {
    let (mut work, rx) = queued(3);
    drop(work.request.response_tx.take());
    drop(rx);
    // Nothing to answer and nothing to run: must return, not panic or hang.
    tokio::time::timeout(Duration::from_secs(3), execute(&ctx(true, true), work))
        .await
        .expect("returns promptly");
}

async fn enqueue(queue: &RequestQueue) -> Result<(u64, ResponseRx), String> {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let (model, prompt) = ("absent".to_string(), "hello".to_string());
    queue
        .enqueue_structured_controlled(model, prompt, params(), contract, flag)
        .await
}

#[tokio::test]
async fn shutdown_drains_queued_structured_work_and_refuses_late_work() {
    let queue = Arc::new(RequestQueue::new(RequestQueueConfig::default()));
    let Ok((_, rx)) = enqueue(&queue).await else {
        panic!("structured enqueue must succeed before shutdown");
    };
    let shutdown = CancellationToken::new();
    shutdown.cancel();
    let handle =
        crate::scheduler::worker_pool::spawn(Arc::clone(&queue), ctx(true, true), shutdown);
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("shutdown must not start queued structured inference")
        .expect("worker pool joined");
    let error = rx.await.expect("explicit terminal").unwrap_err();
    assert!(error.to_lowercase().contains("cancel"), "{error}");
    assert_eq!(queue.structured_len().await, 0);
    assert!(queue.is_closed());
    let late = enqueue(&queue).await;
    assert!(matches!(late, Err(ref m) if *m == QueueError::ShuttingDown.to_string()));
}

#[cfg(feature = "gguf")]
#[test]
fn native_budget_reason_survives_only_the_expected_error_variant() {
    use crate::engine::structured::TOKEN_LIMIT;
    use crate::engine::InferenceError as Native;
    let refusal = Native::OutputFiltered {
        reason: TOKEN_LIMIT.into(),
    };
    assert_eq!(queue_error(generation_error(refusal)), TOKEN_LIMIT);
    for other in [
        Native::ModelError(TOKEN_LIMIT.into()),
        Native::OutputFiltered {
            reason: "structured generation did not complete".into(),
        },
    ] {
        assert_ne!(queue_error(generation_error(other)), TOKEN_LIMIT);
    }
    assert_ne!(
        queue_error(InferenceError::InvalidParams(TOKEN_LIMIT.into())),
        TOKEN_LIMIT
    );
}
