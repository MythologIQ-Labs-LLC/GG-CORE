//! Wire shape and bounds of the selection trace frames (#50).

use super::*;
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage};

fn decode(json: &str) -> Result<IpcMessage, crate::ipc::protocol::ProtocolError> {
    decode_message(json.as_bytes())
}

#[test]
fn minimal_request_decodes_with_defaults() {
    let message = decode(r#"{"type":"selection_trace_request","task":"embedding"}"#)
        .expect("minimal request");
    let IpcMessage::SelectionTraceRequest(request) = message else {
        panic!("expected selection_trace_request")
    };
    assert_eq!(
        request,
        SelectionTraceRequest::new(InferenceTask::Embedding)
    );
    assert_eq!(request.preference, DegradedModelPreference::FastestEligible);
    assert!(request.validate().is_ok());
}

#[test]
fn full_request_round_trips() {
    let request = SelectionTraceRequest::new(InferenceTask::TextGeneration)
        .with_preference(DegradedModelPreference::RequireReadyResident)
        .with_require_streaming(true)
        .with_allowed(vec!["a".into(), "b".into()]);
    let bytes = encode_message(&IpcMessage::SelectionTraceRequest(request.clone())).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["preference"], "require_ready_resident");
    let IpcMessage::SelectionTraceRequest(back) = decode_message(&bytes).unwrap() else {
        panic!("expected selection_trace_request")
    };
    assert_eq!(back, request);
}

#[test]
fn smuggled_evidence_fields_are_refused_at_decode() {
    for forged in [
        r#"{"type":"selection_trace_request","task":"embedding","offers":[]}"#,
        r#"{"type":"selection_trace_request","task":"embedding","evidence_qualified":true}"#,
        r#"{"type":"selection_trace_request","task":"embedding","allow_cold_switch":true}"#,
    ] {
        assert!(decode(forged).is_err(), "{forged}");
    }
}

#[test]
fn unknown_task_and_preference_are_refused() {
    assert!(decode(r#"{"type":"selection_trace_request","task":"ner"}"#).is_err());
    assert!(
        decode(r#"{"type":"selection_trace_request","task":"embedding","preference":"any"}"#)
            .is_err()
    );
    assert!(decode(r#"{"type":"selection_trace_request"}"#).is_err());
}

#[test]
fn validate_enforces_bounds() {
    let base = || SelectionTraceRequest::new(InferenceTask::Embedding);
    let too_many = base().with_allowed((0..65).map(|i| i.to_string()).collect());
    assert!(too_many.validate().is_err());
    assert!(base().with_allowed(vec![String::new()]).validate().is_err());
    assert!(base()
        .with_allowed(vec!["x".repeat(257)])
        .validate()
        .is_err());
    assert!(base()
        .with_allowed(vec!["x".repeat(256)])
        .validate()
        .is_ok());
    let mut floor = base();
    floor.quality_floor_bps = Some(10_001);
    assert!(floor.validate().is_err());
    let mut memory = base();
    memory.max_model_memory_bytes = Some(0);
    assert!(memory.validate().is_err());
    let mut latency = base();
    latency.max_estimated_total_ms = Some(0);
    assert!(latency.validate().is_err());
}

#[test]
fn response_carries_opaque_trace() {
    let trace = serde_json::json!({ "schema_version": 1, "advisory": true });
    let message = IpcMessage::SelectionTraceResponse(SelectionTraceResponse::new(trace.clone()));
    let value: serde_json::Value =
        serde_json::from_slice(&encode_message(&message).unwrap()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "type": "selection_trace_response", "trace": trace })
    );
}
