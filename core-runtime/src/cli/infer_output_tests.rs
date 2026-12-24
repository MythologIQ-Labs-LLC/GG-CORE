//! `infer --json` reply decoding and rendering.

use super::*;
use crate::engine::{FinishReason, InferenceResult};
use crate::ipc::protocol::InferenceErrorCode;

fn reply(response: InferenceResponse) -> Vec<u8> {
    encode_message(&IpcMessage::InferenceResponse(response)).unwrap()
}

fn with_usage(id: u64) -> InferenceResponse {
    InferenceResponse::from_result(
        RequestId(id),
        InferenceResult {
            output: "four".into(),
            tokens_generated: 2,
            finished: true,
            prompt_tokens: Some(6),
            finish_reason: Some(FinishReason::Stop),
        },
    )
}

#[test]
fn json_output_includes_daemon_usage() {
    let decoded = decode_full_reply(&reply(with_usage(1)), RequestId(1)).unwrap();
    let text = serde_json::to_string(&InferJson::from(decoded)).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["output"], "four");
    assert_eq!(value["tokens_generated"], 2);
    assert_eq!(value["prompt_tokens"], 6);
    assert_eq!(value["completion_tokens"], 2);
    assert_eq!(value["finish_reason"], "stop");
}

#[test]
fn legacy_daemon_reply_renders_without_usage_keys() {
    let legacy = InferenceResponse::success(RequestId(1), "x".into(), 1, true);
    let decoded = decode_full_reply(&reply(legacy), RequestId(1)).unwrap();
    let value = serde_json::to_value(InferJson::from(decoded)).unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(object.len(), 2, "{object:?}");
    assert!(object.contains_key("output") && object.contains_key("tokens_generated"));
}

#[test]
fn mismatched_or_failed_replies_are_errors() {
    let wrong = decode_full_reply(&reply(with_usage(2)), RequestId(1)).unwrap_err();
    assert!(matches!(wrong, CliError::Protocol(m) if m.contains("ID mismatch")));
    let failed = InferenceResponse::error_coded(
        RequestId(1),
        "deadline".into(),
        InferenceErrorCode::DeadlineExceeded,
    );
    let err = decode_full_reply(&reply(failed), RequestId(1)).unwrap_err();
    assert!(matches!(err, CliError::Protocol(m) if m == "deadline"));
}

#[tokio::test]
async fn json_with_stream_is_refused_before_connecting() {
    let client = CliIpcClient::new("unused-socket-path".into());
    let params = InferenceParams::default();
    assert_eq!(run_infer(&client, "m", "p", &params, true, true).await, 1);
}
