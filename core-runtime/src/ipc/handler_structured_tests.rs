//! Structured handler mapping (#315): refusal codes, worker-result checks and
//! that no worker or schema diagnostic text is echoed to the caller.

use super::*;
use crate::engine::inference::InferenceResult;
use crate::ipc::protocol_structured::{StructuredOutcome, StructuredParameters};

fn code(response: &Response) -> Option<InferenceErrorCode> {
    match &response.outcome {
        StructuredOutcome::Refused { error_code, .. } => Some(*error_code),
        StructuredOutcome::Complete { .. } => None,
    }
}

fn result(output: &str, tokens: usize, finished: bool) -> InferenceResult {
    InferenceResult {
        output: output.into(),
        tokens_generated: tokens,
        finished,
        prompt_tokens: None,
        finish_reason: None,
    }
}

#[test]
fn enqueue_refusals_map_to_stable_codes() {
    let id = RequestId(1);
    let full = enqueue_refused(id, &QueueError::QueueFull.to_string());
    assert_eq!(code(&full), Some(InferenceErrorCode::AdmissionRejected));
    let closing = enqueue_refused(id, &QueueError::ShuttingDown.to_string());
    assert_eq!(code(&closing), Some(InferenceErrorCode::ShuttingDown));
    let other = enqueue_refused(id, "prompt too large: ~9 tokens (max 1)");
    assert_eq!(code(&other), Some(InferenceErrorCode::InputInvalid));
}

#[test]
fn only_a_finished_in_budget_worker_result_is_complete() {
    let id = RequestId(7);
    let ok = worker_outcome(id, 8, Ok(Ok(result(r#"{"x":1}"#, 3, true))));
    assert!(matches!(
        ok.outcome,
        StructuredOutcome::Complete {
            tokens_generated: 3,
            ..
        }
    ));
    for refused in [
        worker_outcome(id, 8, Ok(Ok(result(r#"{"x":1}"#, 3, false)))),
        worker_outcome(id, 2, Ok(Ok(result(r#"{"x":1}"#, 3, true)))),
        worker_outcome(id, 8, Ok(Ok(result("", 3, true)))),
        worker_outcome(id, 8, Ok(Ok(result(r#"{"x":1}"#, 0, true)))),
    ] {
        assert_eq!(code(&refused), Some(InferenceErrorCode::ExecutionFailed));
    }
}

#[test]
fn worker_errors_are_classified_without_echoing_their_text() {
    let id = RequestId(9);
    let admission = "Inference failed: structured working memory admission refused";
    let refused = worker_outcome(id, 8, Ok(Err(admission.into())));
    assert_eq!(code(&refused), Some(InferenceErrorCode::AdmissionRejected));
    let secret = "Security rejected: model said secret-value-123";
    let refused = worker_outcome(id, 8, Ok(Err(secret.into())));
    let StructuredOutcome::Refused { error, .. } = refused.outcome else {
        panic!("worker error must refuse");
    };
    assert!(!error.contains("secret-value-123"), "{error}");
}

#[tokio::test]
async fn a_dropped_worker_channel_is_an_execution_failure() {
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<InferenceResult, String>>();
    drop(tx);
    let refused = worker_outcome(RequestId(3), 8, rx.await);
    assert_eq!(code(&refused), Some(InferenceErrorCode::ExecutionFailed));
}

#[test]
fn preparation_refuses_invalid_requests_before_any_queue_access() {
    let request = StructuredInferenceRequest {
        request_id: RequestId(4),
        model_id: "m".into(),
        prompt: "p".into(),
        schema_json: r#"{"type":"string"}"#.into(),
        parameters: StructuredParameters {
            max_tokens: 8,
            temperature: 0.7,
            top_p: 0.9,
            top_k: 40,
            timeout_ms: 1000,
        },
    };
    let Err(refused) = prepare(&request) else {
        panic!("a non-object root schema must be refused");
    };
    let expected = if cfg!(feature = "gguf") {
        InferenceErrorCode::InputInvalid
    } else {
        InferenceErrorCode::UnsupportedTask
    };
    assert_eq!(code(&refused), Some(expected));
}

#[test]
fn only_exact_reserved_queue_reason_reaches_the_wire() {
    use crate::engine::structured::TOKEN_LIMIT;
    for message in [TOKEN_LIMIT.to_owned(), format!("{TOKEN_LIMIT} extra")] {
        let expected = message == TOKEN_LIMIT;
        let reply = worker_outcome(RequestId(1), 1, Ok(Err(message)));
        assert_eq!(code(&reply), Some(InferenceErrorCode::ExecutionFailed));
        let StructuredOutcome::Refused { error, .. } = reply.outcome else {
            panic!("expected refusal");
        };
        assert_eq!(error == TOKEN_LIMIT, expected);
    }
}
