//! Usage accounting: finish-reason mapping and additive wire compatibility.

use serde_json::{json, Value};

use super::*;
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage};

fn result(prompt: Option<usize>, reason: Option<FinishReason>) -> InferenceResult {
    InferenceResult {
        output: "hi".into(),
        tokens_generated: 3,
        finished: true,
        prompt_tokens: prompt,
        finish_reason: reason,
    }
}

#[test]
fn engine_finish_reasons_map_to_the_five_wire_values() {
    let cases = [
        (FinishReason::Stop, WireFinishReason::Stop),
        (FinishReason::ContentFiltered, WireFinishReason::Stop),
        (FinishReason::MaxTokens, WireFinishReason::Length),
        (FinishReason::Timeout, WireFinishReason::Deadline),
        (FinishReason::Cancelled, WireFinishReason::Cancelled),
    ];
    for (engine, wire) in cases {
        assert_eq!(WireFinishReason::from_engine(&engine), wire, "{engine:?}");
    }
    let names: Vec<Value> = [
        WireFinishReason::Stop,
        WireFinishReason::Length,
        WireFinishReason::Cancelled,
        WireFinishReason::Deadline,
        WireFinishReason::Error,
    ]
    .iter()
    .map(|r| serde_json::to_value(r).unwrap())
    .collect();
    assert_eq!(
        names,
        vec![
            json!("stop"),
            json!("length"),
            json!("cancelled"),
            json!("deadline"),
            json!("error")
        ]
    );
}

#[test]
fn error_codes_map_to_cancelled_deadline_or_error() {
    use InferenceErrorCode as C;
    assert_eq!(
        WireFinishReason::from_error_code(C::Cancelled),
        WireFinishReason::Cancelled
    );
    assert_eq!(
        WireFinishReason::from_error_code(C::DeadlineExceeded),
        WireFinishReason::Deadline
    );
    for code in [C::AdmissionRejected, C::ExecutionFailed, C::InputInvalid] {
        assert_eq!(
            WireFinishReason::from_error_code(code),
            WireFinishReason::Error
        );
    }
    let failed = InferenceResponse::error_coded(RequestId(1), "x".into(), C::Cancelled);
    assert_eq!(failed.finish_reason, Some(WireFinishReason::Cancelled));
    assert_eq!(failed.completion_tokens, None);
    let plain = InferenceResponse::error(RequestId(1), "x".into());
    assert_eq!(plain.error_code, Some(C::ExecutionFailed));
    assert_eq!(plain.finish_reason, Some(WireFinishReason::Error));
}

#[test]
fn success_from_result_carries_backend_usage_only() {
    let full = InferenceResponse::from_result(
        RequestId(4),
        result(Some(11), Some(FinishReason::MaxTokens)),
    );
    assert_eq!(full.prompt_tokens, Some(11));
    assert_eq!(full.completion_tokens, Some(3));
    assert_eq!(full.tokens_generated, 3);
    assert_eq!(full.finish_reason, Some(WireFinishReason::Length));
    let unknown = InferenceResponse::from_result(RequestId(4), result(None, None));
    assert_eq!(unknown.prompt_tokens, None);
    assert_eq!(unknown.finish_reason, None);
    assert_eq!(unknown.completion_tokens, Some(3));
}

#[test]
fn new_response_serializes_usage_and_round_trips() {
    let response =
        InferenceResponse::from_result(RequestId(9), result(Some(5), Some(FinishReason::Stop)));
    let bytes = encode_message(&IpcMessage::InferenceResponse(response)).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["prompt_tokens"], json!(5));
    assert_eq!(wire["completion_tokens"], json!(3));
    assert_eq!(wire["finish_reason"], json!("stop"));
    match decode_message(&bytes).unwrap() {
        IpcMessage::InferenceResponse(r) => {
            assert_eq!(r.prompt_tokens, Some(5));
            assert_eq!(r.finish_reason, Some(WireFinishReason::Stop));
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

/// An older daemon's reply (no usage keys) still parses; `success` without
/// usage serializes exactly the pre-usage shape.
#[test]
fn old_response_shape_parses_and_plain_success_keeps_it() {
    let old = br#"{"type":"inference_response","request_id":2,"output":"o","tokens_generated":1,"finished":true,"error":null}"#;
    match decode_message(old).unwrap() {
        IpcMessage::InferenceResponse(r) => {
            assert_eq!(r.output, "o");
            assert!(r.prompt_tokens.is_none() && r.completion_tokens.is_none());
            assert!(r.finish_reason.is_none());
        }
        other => panic!("unexpected frame: {other:?}"),
    }
    let plain = InferenceResponse::success(RequestId(2), "o".into(), 1, true);
    let wire = serde_json::to_value(&plain).unwrap();
    let keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys.len(),
        5,
        "plain success must keep the legacy keys only: {keys:?}"
    );
}

/// A new reply parses into a type that predates the usage fields (an older
/// client ignores unknown keys).
#[test]
fn new_response_parses_into_the_legacy_shape() {
    #[derive(serde::Deserialize)]
    struct LegacyResponse {
        request_id: RequestId,
        output: String,
        tokens_generated: usize,
        finished: bool,
        error: Option<String>,
    }
    let response = InferenceResponse::from_result(
        RequestId(3),
        result(Some(8), Some(FinishReason::MaxTokens)),
    );
    let text = serde_json::to_string(&response).unwrap();
    let legacy: LegacyResponse = serde_json::from_str(&text).unwrap();
    assert_eq!(legacy.request_id, RequestId(3));
    assert_eq!(legacy.output, "hi");
    assert_eq!(legacy.tokens_generated, 3);
    assert!(legacy.finished && legacy.error.is_none());
}

#[test]
fn stream_terminals_carry_finish_reason_and_old_chunks_parse() {
    let cancelled = StreamChunk::error(RequestId(1), "cancelled".into())
        .with_finish_reason(WireFinishReason::Cancelled);
    assert_eq!(cancelled.finish_reason, Some(WireFinishReason::Cancelled));
    let failed = StreamChunk::error(RequestId(1), "boom".into());
    assert_eq!(failed.finish_reason, Some(WireFinishReason::Error));
    let data = serde_json::to_value(StreamChunk::token(RequestId(1), 7)).unwrap();
    assert!(data.get("finish_reason").is_none());
    assert!(data.get("prompt_tokens").is_none());
    let complete = serde_json::to_value(StreamChunk::complete(RequestId(1))).unwrap();
    assert!(complete.get("finish_reason").is_none());
    let old = br#"{"type":"stream_chunk","request_id":1,"token":5,"is_final":true,"error":null}"#;
    match decode_message(old).unwrap() {
        IpcMessage::StreamChunk(c) => {
            assert!(c.is_final && c.finish_reason.is_none());
            assert!(c.completion_tokens.is_none());
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[test]
fn clean_stream_completion_carries_engine_usage() {
    let usage = crate::engine::StreamUsage::measured(21, 5, false);
    let chunk = StreamChunk::complete(RequestId(2)).with_usage(&usage);
    assert!(chunk.is_final && chunk.error.is_none());
    assert_eq!(chunk.prompt_tokens, Some(21));
    assert_eq!(chunk.completion_tokens, Some(5));
    assert_eq!(chunk.finish_reason, Some(WireFinishReason::Length));
    let unknown = StreamChunk::complete(RequestId(2)).with_usage(&Default::default());
    let wire = serde_json::to_value(&unknown).unwrap();
    assert!(wire.get("finish_reason").is_none());
    assert!(wire.get("completion_tokens").is_none());
}
