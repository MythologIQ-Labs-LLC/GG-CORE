use super::*;
use crate::engine::{InferenceCapability, InferenceConfig, InferenceInput, InferenceParams, TokenStream};
use crate::scheduler::{Priority, RequestQueueConfig};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;

fn tier() -> AdaptiveTier {
    AdaptiveTier {
        id: "tier".into(),
        path: "models/tier.gguf".into(),
        sha256: "a".repeat(64),
        artifact_manifest: None,
    }
}

#[tokio::test]
async fn transport_classes_cancelled_and_foreign_work_are_distinct() {
    let q = RequestQueue::new(RequestQueueConfig::default());
    let params = InferenceParams { timeout_ms: None, ..Default::default() };
    let flag = Arc::new(AtomicBool::new(false));
    let (_id, _rx) = q.enqueue_controlled("tier".into(), "p".into(), params.clone(),
        Priority::Normal, flag.clone()).await.unwrap();
    q.enqueue("foreign".into(), "p".into(), params.clone(), Priority::Normal).await.unwrap();
    let (tx, _stream) = TokenStream::new(4, crate::engine::StreamBound::default());
    q.enqueue_streaming("tier".into(), "p".into(), InferenceConfig::default(), tx).await.unwrap();
    let (_id, _typed) = q.enqueue_typed_controlled("encoder".into(), InferenceInput::Text("p".into()),
        InferenceCapability::Embedding, params, Arc::new(AtomicBool::new(false))).await.unwrap();
    let t = [tier()];
    let unary = q.adaptive_pressure(&t, false).await;
    assert_eq!((unary.matching, unary.other_pending), (1, 3));
    let streaming = q.adaptive_pressure(&t, true).await;
    assert_eq!((streaming.matching, streaming.other_pending), (1, 3));
    flag.store(true, Ordering::Release);
    let unary = q.adaptive_pressure(&t, false).await;
    assert_eq!((unary.matching, unary.other_pending, unary.oldest_wait_ms), (0, 3, 0));
}

#[test]
fn oldest_age_is_maximum_and_clock_anomalies_do_not_wrap() {
    let now = Instant::now();
    let mut p = QueuePressure::default();
    p.add(true, now - Duration::from_millis(300), now);
    p.add(true, now - Duration::from_millis(100), now);
    p.add(false, now - Duration::from_secs(5), now);
    p.add(true, now + Duration::from_secs(1), now);
    assert_eq!(p, QueuePressure { matching: 3, other_pending: 1, oldest_wait_ms: 300 });
}
