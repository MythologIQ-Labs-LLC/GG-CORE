//! Regression: an oversized typed batch is refused with the specific,
//! daemon-identical reason, before any connection (Linux A12 run 47891551117,
//! `typed-specific-refusal-not-proven:batch-limit`).

use super::*;
use crate::cli::CliIpcClient;
use crate::engine::MAX_BATCH_SIZE;
use crate::ipc::protocol::RequestId;

/// The exact phrase the installed qualification gate requires on stderr.
const GATE_PHRASE: &str = "batch exceeds maximum size";

fn request(task: TypedTask, count: usize) -> TypedInferenceRequest {
    let input = match count {
        1 => TypedInput::Single("x".into()),
        n => TypedInput::Batch(vec!["x".into(); n]),
    };
    TypedInferenceRequest {
        request_id: RequestId(1),
        model_id: "m".into(),
        task,
        input,
        timeout_ms: Some(1_000),
    }
}

/// Rendered exactly as `run_typed` prints a send failure.
fn stderr_line(error: &CliError) -> String {
    format!("Error: {error}").to_lowercase()
}

#[test]
fn oversized_embedding_batch_names_the_batch_limit() {
    let error = ReplyShape::from_request(&request(TypedTask::Embedding, MAX_BATCH_SIZE + 1))
        .expect_err("33 items must be refused");
    let line = stderr_line(&error);
    assert!(line.contains(GATE_PHRASE), "{line}");
    assert!(line.contains("33 > 32"), "{line}");
    assert!(
        !line.contains("unsupported typed task/input shape"),
        "{line}"
    );
}

#[test]
fn client_and_daemon_share_one_batch_refusal_wording() {
    let daemon = crate::engine::InferenceInput::TextBatch(vec!["x".into(); MAX_BATCH_SIZE + 1])
        .validate()
        .expect_err("daemon refuses 33 items")
        .to_string();
    let client = ReplyShape::from_request(&request(TypedTask::Embedding, MAX_BATCH_SIZE + 1))
        .expect_err("client refuses 33 items");
    assert_eq!(client.to_string(), format!("Protocol error: {daemon}"));
}

#[test]
fn bounded_batches_and_singles_keep_their_shapes() {
    for count in [2, MAX_BATCH_SIZE] {
        assert_eq!(
            ReplyShape::from_request(&request(TypedTask::Embedding, count)).unwrap(),
            ReplyShape::Batch(count)
        );
    }
    assert_eq!(
        ReplyShape::from_request(&request(TypedTask::Embedding, 1)).unwrap(),
        ReplyShape::Embedding
    );
    assert_eq!(
        ReplyShape::from_request(&request(TypedTask::TextClassification, 1)).unwrap(),
        ReplyShape::Classification
    );
}

#[test]
fn empty_batch_and_classification_batch_stay_refused() {
    let empty = ReplyShape::from_request(&request(TypedTask::Embedding, 0)).unwrap_err();
    assert!(stderr_line(&empty).contains("batch cannot be empty"));
    let batch = ReplyShape::from_request(&request(TypedTask::TextClassification, 2)).unwrap_err();
    assert!(stderr_line(&batch).contains("unsupported typed task/input shape"));
}

// No daemon exists at this path: reaching the specific refusal proves the
// oversized batch is refused before any connection or frame is attempted.
#[tokio::test]
async fn oversized_batch_is_refused_before_connecting() {
    let missing = if cfg!(windows) {
        r"\\.\pipe\gg-core-typed-batch-limit-absent".to_string()
    } else {
        "/nonexistent/gg-core-typed-batch-limit.sock".to_string()
    };
    let error = CliIpcClient::new(missing)
        .send_typed(request(TypedTask::Embedding, MAX_BATCH_SIZE + 1))
        .await
        .expect_err("must be refused");
    assert!(stderr_line(&error).contains(GATE_PHRASE), "{error}");
}
