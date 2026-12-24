//! Prefix-reuse scopes ride the queue unchanged: the request a worker
//! dequeues carries exactly the scope its producer enqueued, and every
//! unscoped entry point enqueues `None`.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::engine::{InferenceConfig, InferenceParams, ReuseScope, StreamBound, TokenStream};
use crate::scheduler::{Priority, RequestQueue, RequestQueueConfig};

const SCOPE_A: ReuseScope = [0xA1; 32];
const SCOPE_B: ReuseScope = [0xB2; 32];

fn queue() -> RequestQueue {
    RequestQueue::new(RequestQueueConfig::default())
}

fn flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[tokio::test]
async fn unary_requests_carry_their_scope_to_the_worker() {
    let q = queue();
    let p = InferenceParams::default;
    q.enqueue_controlled_scoped(
        "m".into(),
        "a".into(),
        p(),
        Priority::Normal,
        flag(),
        Some(SCOPE_A),
    )
    .await
    .unwrap();
    q.enqueue_controlled_scoped(
        "m".into(),
        "b".into(),
        p(),
        Priority::Normal,
        flag(),
        Some(SCOPE_B),
    )
    .await
    .unwrap();
    q.enqueue_controlled_scoped("m".into(), "c".into(), p(), Priority::Normal, flag(), None)
        .await
        .unwrap();
    let mut seen = Vec::new();
    while let Some(request) = q.dequeue().await {
        seen.push((request.prompt.clone(), request.reuse_scope));
    }
    assert_eq!(
        seen,
        vec![
            ("a".to_string(), Some(SCOPE_A)),
            ("b".to_string(), Some(SCOPE_B)),
            ("c".to_string(), None),
        ]
    );
}

#[tokio::test]
async fn unscoped_unary_entry_points_enqueue_none() {
    let q = queue();
    let p = InferenceParams::default;
    q.enqueue("m".into(), "1".into(), p(), Priority::Normal)
        .await
        .unwrap();
    q.enqueue_with_response("m".into(), "2".into(), p(), Priority::Normal)
        .await
        .unwrap();
    q.enqueue_controlled("m".into(), "3".into(), p(), Priority::Normal, flag())
        .await
        .unwrap();
    let mut count = 0;
    while let Some(request) = q.dequeue().await {
        assert_eq!(request.reuse_scope, None, "{}", request.prompt);
        count += 1;
    }
    assert_eq!(count, 3);
}

#[tokio::test]
async fn streams_carry_their_scope_and_unscoped_streams_carry_none() {
    let q = queue();
    let (tx_a, _rx_a) = TokenStream::new(4, StreamBound::default());
    let (tx_b, _rx_b) = TokenStream::new(4, StreamBound::default());
    let (tx_c, _rx_c) = TokenStream::new(4, StreamBound::default());
    let cfg = InferenceConfig::default;
    let cancel = CancellationToken::new;
    q.enqueue_streaming_scoped("m".into(), "a".into(), cfg(), tx_a, cancel(), Some(SCOPE_A))
        .await
        .unwrap();
    q.enqueue_streaming_controlled("m".into(), "b".into(), cfg(), tx_b, cancel())
        .await
        .unwrap();
    q.enqueue_streaming("m".into(), "c".into(), cfg(), tx_c)
        .await
        .unwrap();
    let a = q.dequeue_streaming().await.unwrap();
    assert_eq!((a.prompt.as_str(), a.reuse_scope), ("a", Some(SCOPE_A)));
    assert!(a.deadline.is_some(), "scoped streams keep their deadline");
    let b = q.dequeue_streaming().await.unwrap();
    assert_eq!(b.reuse_scope, None);
    let c = q.dequeue_streaming().await.unwrap();
    assert_eq!(c.reuse_scope, None);
}

#[test]
fn direct_construction_has_no_scope() {
    let request =
        crate::scheduler::QueuedRequest::new(1, "m".into(), "p".into(), InferenceParams::default());
    assert_eq!(request.reuse_scope, None);
}
