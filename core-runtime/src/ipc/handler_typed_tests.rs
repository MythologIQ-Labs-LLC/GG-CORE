//! Model-free typed handler regression tests against the real queue.
//! No worker runs; these are admission/lifecycle tests, not ONNX proof.

use super::*;
use crate::engine::EmbeddingResult;
use crate::ipc::protocol_typed::{TypedInput, TypedTask};
use crate::{Runtime, RuntimeConfig};
use std::future::{poll_fn, Future};
use std::task::Poll;

fn runtime() -> Runtime {
    Runtime::new(RuntimeConfig {
        auth_token: "typed-admission-regression-test-secret".into(),
        ..Default::default()
    })
}

fn request(timeout_ms: Option<u64>) -> TypedInferenceRequest {
    TypedInferenceRequest {
        request_id: RequestId(171),
        model_id: "waiting-model".into(),
        task: TypedTask::Embedding,
        input: TypedInput::Single("typed admission test".into()),
        timeout_ms,
    }
}

fn assert_stopped(response: TypedInferenceResponse, code: InferenceErrorCode) {
    assert_eq!(response.request_id.0, 171);
    assert_eq!(response.error_code, Some(code));
    assert!(response.result.is_none());
    assert!(response.error.is_some());
}

#[tokio::test]
async fn cancellation_during_enqueue_lock_contention_does_not_admit() {
    let rt = runtime();
    let lock = rt.request_queue.hold_typed_enqueue_lock().await;
    let cancel = CancellationToken::new();
    let mut call = Box::pin(
        rt.ipc_handler
            .handle_typed_controlled(request(None), cancel.clone()),
    );
    // Poll into the actual queue-lock wait before cancelling. No sleeps or
    // scheduling assumptions; the lock remains held until after the reply.
    poll_fn(|cx| {
        assert!(matches!(call.as_mut().poll(cx), Poll::Pending));
        Poll::Ready(())
    })
    .await;
    cancel.cancel();
    let response = tokio::time::timeout(Duration::from_secs(3), call)
        .await
        .expect("caller cancellation must not await the queue lock");
    assert_stopped(response, InferenceErrorCode::Cancelled);
    drop(lock);
    assert_eq!(rt.request_queue.typed_len().await, 0);
}

#[tokio::test]
async fn deadline_during_enqueue_lock_contention_does_not_admit() {
    let rt = runtime();
    let lock = rt.request_queue.hold_typed_enqueue_lock().await;
    let call = rt
        .ipc_handler
        .handle_typed_controlled(request(Some(50)), CancellationToken::new());
    let response = tokio::time::timeout(Duration::from_secs(3), call)
        .await
        .expect("caller deadline must not await the queue lock");
    assert_stopped(response, InferenceErrorCode::DeadlineExceeded);
    drop(lock);
    assert_eq!(rt.request_queue.typed_len().await, 0);
}

#[tokio::test]
async fn precancelled_typed_request_never_enters_available_queue() {
    let rt = runtime();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let response = rt
        .ipc_handler
        .handle_typed_controlled(request(None), cancel)
        .await;
    assert_stopped(response, InferenceErrorCode::Cancelled);
    assert_eq!(rt.request_queue.typed_len().await, 0);
}

#[tokio::test]
async fn completed_worker_result_still_wins_a_racing_cancellation() {
    let rt = runtime();
    let cancel = CancellationToken::new();
    let mut call = Box::pin(
        rt.ipc_handler
            .handle_typed_controlled(request(None), cancel.clone()),
    );
    poll_fn(|cx| {
        assert!(matches!(call.as_mut().poll(cx), Poll::Pending));
        Poll::Ready(())
    })
    .await;
    let queued = rt
        .request_queue
        .dequeue_typed()
        .await
        .expect("admitted request");
    queued.respond(Ok(InferenceOutput::Embedding(EmbeddingResult {
        vector: vec![1.0],
        dimensions: 1,
    })));
    cancel.cancel();
    let response = tokio::time::timeout(Duration::from_secs(3), call)
        .await
        .unwrap();
    assert!(response.error_code.is_none());
    assert!(matches!(response.result, Some(TypedResult::Embedding(_))));
}
