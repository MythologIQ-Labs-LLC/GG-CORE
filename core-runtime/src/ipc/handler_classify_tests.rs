//! `classify_worker_error` cases (moved from `handler.rs`; Section 4 Razor).

use super::*;

#[test]
fn context_overflow_is_input_invalid() {
    for msg in [
        "Context length exceeded: max 4096, got 5000",
        "Inference failed: Input validation failed: prompt contains 5000 tokens, \
         leaving no room in the 4096-token context",
    ] {
        assert_eq!(classify_worker_error(msg), InferenceErrorCode::InputInvalid);
    }
}

#[test]
fn other_worker_errors_keep_their_codes() {
    assert_eq!(
        classify_worker_error("Queue full: 3/3 pending requests"),
        InferenceErrorCode::AdmissionRejected
    );
    assert_eq!(
        classify_worker_error("Model not loaded: qwen"),
        InferenceErrorCode::ModelNotLoaded
    );
    assert_eq!(
        classify_worker_error("Inference failed: Model error: decode: -1"),
        InferenceErrorCode::ExecutionFailed
    );
}

#[test]
fn stopped_requests_get_explicit_codes() {
    let cancelled = crate::engine::inference::InferenceError::Cancelled.to_string();
    assert_eq!(
        classify_worker_error(&cancelled),
        InferenceErrorCode::Cancelled
    );
    let expired = crate::engine::inference::InferenceError::DeadlineExceeded { timeout_ms: 350 };
    assert_eq!(
        classify_worker_error(&expired.to_string()),
        InferenceErrorCode::DeadlineExceeded
    );
}
