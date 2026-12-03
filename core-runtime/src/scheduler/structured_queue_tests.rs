//! Structured lane of the shared request queue (#315): one global pending
//! bound across all four lanes, caller-owned cancellation, skip-on-dequeue
//! for stopped work, shutdown refusal and fail-closed parameter admission.

use super::*;
use crate::engine::structured::MAX_STRUCTURED_OUTPUT_TOKENS;
use crate::engine::InferenceCapability;
use crate::scheduler::{Priority, RequestQueueConfig};
use std::time::Duration;

const SCHEMA: &[u8] = br#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

fn params() -> InferenceParams {
    InferenceParams {
        timeout_ms: Some(60_000),
        ..Default::default()
    }
}

async fn enqueue_with(
    queue: &RequestQueue,
    params: InferenceParams,
    flag: Arc<AtomicBool>,
) -> Result<(u64, ResponseRx), String> {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    queue
        .enqueue_structured_controlled("m".into(), "hello".into(), params, contract, flag)
        .await
}

async fn enqueue(queue: &RequestQueue) -> Result<(u64, ResponseRx), String> {
    enqueue_with(queue, params(), Arc::new(AtomicBool::new(false))).await
}

fn is_message(result: &Result<(u64, ResponseRx), String>, expected: QueueError) -> bool {
    matches!(result, Err(message) if *message == expected.to_string())
}

#[tokio::test]
async fn structured_work_shares_the_global_pending_bound_with_every_lane() {
    let queue = RequestQueue::new(RequestQueueConfig {
        max_pending: 2,
        ..Default::default()
    });
    let main = queue
        .enqueue("m".into(), "main".into(), params(), Priority::Normal)
        .await;
    assert!(main.is_ok());
    assert!(enqueue(&queue).await.is_ok());
    // Full: a structured, main or typed enqueue is refused alike.
    assert!(is_message(&enqueue(&queue).await, QueueError::QueueFull));
    let main = queue
        .enqueue("m".into(), "late".into(), params(), Priority::Normal)
        .await;
    assert!(matches!(main, Err(QueueError::QueueFull)));
    let typed = queue
        .enqueue_typed_controlled(
            "m".into(),
            InferenceInput::Text("late".into()),
            InferenceCapability::Embedding,
            params(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
    assert!(matches!(typed, Err(QueueError::QueueFull)));
    assert_eq!(queue.structured_len().await, 1);
}

#[tokio::test]
async fn cancel_reaches_the_caller_flag_and_dequeue_skips_with_an_explicit_error() {
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let flag = Arc::new(AtomicBool::new(false));
    let Ok((id, rx)) = enqueue_with(&queue, params(), Arc::clone(&flag)).await else {
        panic!("structured enqueue must succeed");
    };
    assert!(
        queue.cancel(id).await,
        "pending structured work is cancellable"
    );
    assert!(
        flag.load(Ordering::Acquire),
        "the caller-owned flag observes it"
    );
    assert!(
        queue.dequeue_structured().await.is_none(),
        "cancelled work never runs"
    );
    let error = rx.await.expect("explicit terminal").unwrap_err();
    assert!(error.to_lowercase().contains("cancel"), "{error}");
    assert_eq!(queue.structured_len().await, 0);
    assert!(!queue.cancel(id).await, "nothing is left to cancel");
}

#[tokio::test]
async fn expired_structured_work_is_skipped_and_answered() {
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let short = InferenceParams {
        timeout_ms: Some(1),
        ..Default::default()
    };
    let Ok((_, rx)) = enqueue_with(&queue, short, Arc::new(AtomicBool::new(false))).await else {
        panic!("structured enqueue must succeed");
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(queue.dequeue_structured().await.is_none());
    assert!(rx.await.expect("explicit terminal").is_err());
}

#[tokio::test]
async fn live_structured_work_is_dequeued_in_order() {
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let Ok((first, _rx1)) = enqueue(&queue).await else {
        panic!("first enqueue");
    };
    let Ok((second, _rx2)) = enqueue(&queue).await else {
        panic!("second enqueue");
    };
    assert_eq!(
        queue.dequeue_structured().await.map(|w| w.request.id),
        Some(first)
    );
    assert_eq!(
        queue.dequeue_structured().await.map(|w| w.request.id),
        Some(second)
    );
}

#[tokio::test]
async fn non_unary_or_unbounded_parameters_are_refused_at_enqueue() {
    let queue = RequestQueue::new(RequestQueueConfig::default());
    let refused = [
        InferenceParams {
            stream: true,
            ..params()
        },
        InferenceParams {
            timeout_ms: None,
            ..params()
        },
        InferenceParams {
            max_tokens: 0,
            ..params()
        },
        InferenceParams {
            max_tokens: MAX_STRUCTURED_OUTPUT_TOKENS + 1,
            ..params()
        },
    ];
    for params in refused {
        let flag = Arc::new(AtomicBool::new(false));
        assert!(enqueue_with(&queue, params, flag).await.is_err());
    }
    assert_eq!(queue.structured_len().await, 0);
}

#[tokio::test]
async fn a_closed_queue_refuses_structured_work() {
    let queue = RequestQueue::new(RequestQueueConfig::default());
    queue.close().await;
    assert!(is_message(&enqueue(&queue).await, QueueError::ShuttingDown));
}
