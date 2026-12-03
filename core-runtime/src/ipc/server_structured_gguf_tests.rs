//! Connection lifecycle of admitted structured work (gguf builds, where the
//! request validates and queues). No worker runs and no model is needed.

use super::*;

/// Poll the queue until `n` structured requests still have a clear stop flag.
async fn live_becomes(queue: &RequestQueue, n: usize) -> bool {
    for _ in 0..300 {
        if queue.structured_live_len().await == n {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn duplicate_active_id_gets_409_and_cancel_answers_exactly_once() {
    let (_rt, handler, queue) = daemon(true);
    let (mut client, task) = connect(handler);
    authenticate(&mut client).await;
    send(&mut client, structured(5, 60_000)).await;
    send(&mut client, structured(5, 60_000)).await;
    let reply = receive(&mut client).await;
    assert!(
        matches!(reply, IpcMessage::Error { code: 409, .. }),
        "{reply:?}"
    );
    assert!(
        live_becomes(&queue, 1).await,
        "only the first request queued"
    );
    let cancel = IpcMessage::CancelRequest {
        request_id: RequestId(5),
    };
    send(&mut client, cancel).await;
    let (mut acked, mut refused) = (false, false);
    for _ in 0..2 {
        match receive(&mut client).await {
            IpcMessage::CancelResponse {
                request_id,
                cancelled,
            } => {
                assert!(request_id.0 == 5 && cancelled, "active work is cancellable");
                acked = true;
            }
            other => {
                assert!(refused_with(other, 5, InferenceErrorCode::Cancelled));
                refused = true;
            }
        }
    }
    assert!(acked && refused, "cancel ACK and one explicit refusal");
    assert!(live_becomes(&queue, 0).await, "the queued work was stopped");
    drop(client);
    task.await.expect("connection task");
}

#[tokio::test]
async fn disconnect_stops_pending_structured_work() {
    let (_rt, handler, queue) = daemon(true);
    let (mut client, task) = connect(handler);
    authenticate(&mut client).await;
    send(&mut client, structured(6, 60_000)).await;
    assert!(live_becomes(&queue, 1).await, "the request was admitted");
    drop(client);
    task.await.expect("connection task");
    assert!(
        live_becomes(&queue, 0).await,
        "disconnect raised the stop flag"
    );
}

#[tokio::test]
async fn the_wall_clock_deadline_refuses_pending_work() {
    let (_rt, handler, queue) = daemon(true);
    let (mut client, task) = connect(handler);
    authenticate(&mut client).await;
    let start = std::time::Instant::now();
    send(&mut client, structured(7, 80)).await;
    let reply = receive(&mut client).await;
    assert!(refused_with(reply, 7, InferenceErrorCode::DeadlineExceeded));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(live_becomes(&queue, 0).await);
    drop(client);
    task.await.expect("connection task");
}

#[tokio::test]
async fn an_invalid_schema_is_refused_without_queueing() {
    let (_rt, handler, queue) = daemon(true);
    let (mut client, task) = connect(handler);
    authenticate(&mut client).await;
    let IpcMessage::StructuredInferenceRequest(mut request) = structured(8, 1000) else {
        unreachable!()
    };
    request.schema_json =
        r#"{"type":"object","properties":{},"required":[],"additionalProperties":true}"#.into();
    send(&mut client, IpcMessage::StructuredInferenceRequest(request)).await;
    let reply = receive(&mut client).await;
    assert!(refused_with(reply, 8, InferenceErrorCode::InputInvalid));
    assert!(live_becomes(&queue, 0).await);
    drop(client);
    task.await.expect("connection task");
}
