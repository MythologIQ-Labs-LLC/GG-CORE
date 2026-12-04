use super::*;
use crate::engine::{InferenceCapability, InferenceConfig, InferenceInput, InferenceParams, TokenStream};
use crate::scheduler::{Priority, RequestQueueConfig};
use std::sync::{atomic::AtomicBool, Arc};

#[tokio::test]
async fn pinned_queued_and_dispatched_requests_block_switch() {
    let q = RequestQueue::new(RequestQueueConfig::default());
    let params = InferenceParams { timeout_ms: Some(60_000), ..Default::default() };
    let flag = Arc::new(AtomicBool::new(false));
    let (_id, _rx) = q.enqueue_controlled("old".into(), "p".into(), params.clone(),
        Priority::Normal, flag.clone()).await.unwrap();
    assert!(q.try_adaptive_switch("old").await.is_none());
    let dispatch = q.adaptive_dispatch().await;
    assert!(q.dequeue().await.is_some());
    assert!(q.try_adaptive_switch("old").await.is_none());
    drop(dispatch);
    assert!(q.try_adaptive_switch("old").await.is_some());

    let (tx, _rx) = TokenStream::new(4, crate::engine::StreamBound::default());
    q.enqueue_streaming("old".into(), "p".into(), InferenceConfig::default(), tx).await.unwrap();
    assert!(q.try_adaptive_switch("old").await.is_none());
    q.dequeue_streaming().await.unwrap().cancelled.cancel();
    let (_id, _rx) = q.enqueue_typed_controlled("old".into(), InferenceInput::Text("p".into()),
        InferenceCapability::Embedding, params.clone(), flag.clone()).await.unwrap();
    assert!(q.try_adaptive_switch("old").await.is_none());
    q.dequeue_typed().await.unwrap().cancelled.store(true, Ordering::Release);

    let contract = crate::engine::structured::StructuredContract::compile(
        br#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#
    ).unwrap();
    let (_id, _rx) = q.enqueue_structured_controlled("old".into(), "p".into(), params,
        contract, Arc::new(AtomicBool::new(false))).await.unwrap();
    assert!(q.try_adaptive_switch("old").await.is_none());
    assert!(q.try_adaptive_switch("unrelated").await.is_some());
}

#[tokio::test]
async fn switch_ownership_refuses_new_admission_and_reopens_on_drop() {
    let q = RequestQueue::new(RequestQueueConfig::default());
    let guard = q.try_adaptive_switch("old").await.expect("idle");
    let result = q.enqueue("old".into(), "p".into(), InferenceParams::default(), Priority::Normal).await;
    assert!(matches!(result, Err(QueueError::AdaptiveSwitching)));
    drop(guard);
    assert!(q.enqueue("old".into(), "p".into(), InferenceParams::default(), Priority::Normal).await.is_ok());
    q.close().await;
    assert!(q.try_adaptive_switch("old").await.is_none());
}

#[tokio::test]
async fn all_lanes_refuse_admission_during_transition() {
    let q = RequestQueue::new(RequestQueueConfig::default());
    let guard = q.try_adaptive_switch("old").await.unwrap();
    let params = InferenceParams { timeout_ms: Some(60_000), ..Default::default() };
    let (tx, _rx) = TokenStream::new(4, crate::engine::StreamBound::default());
    assert!(matches!(q.enqueue_streaming("old".into(), "p".into(), InferenceConfig::default(), tx).await,
        Err(QueueError::AdaptiveSwitching)));
    assert!(matches!(q.enqueue_typed_controlled("old".into(), InferenceInput::Text("p".into()),
        InferenceCapability::Embedding, params.clone(), Arc::new(AtomicBool::new(false))).await,
        Err(QueueError::AdaptiveSwitching)));
    let contract = crate::engine::structured::StructuredContract::compile(
        br#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#
    ).unwrap();
    let result = q.enqueue_structured_controlled("old".into(), "p".into(), params, contract,
        Arc::new(AtomicBool::new(false))).await;
    assert!(matches!(result, Err(message) if message == QueueError::AdaptiveSwitching.to_string()));
    drop(guard);
    assert!(q.try_adaptive_switch("old").await.is_some());
}
