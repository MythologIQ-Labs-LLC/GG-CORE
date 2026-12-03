//! External-crate wire contract for the additive selection trace frames
//! (#50, #112). This is NOT installed-product acceptance.

use gg_core::ipc::protocol::{
    decode_message, encode_message, IpcMessage, SelectionTraceRequest, SelectionTraceResponse,
    SELECTION_TRACE_FEATURE,
};
use gg_core::models::backend_capabilities::InferenceTask;
use gg_core::models::model_selection_policy::DegradedModelPreference;
use serde_json::{json, Value};

#[test]
fn minimal_request_has_a_stable_wire_shape_and_defaults() {
    let request = SelectionTraceRequest::new(InferenceTask::TextGeneration);
    let bytes = encode_message(&IpcMessage::SelectionTraceRequest(request.clone())).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value,
        json!({
            "type": "selection_trace_request",
            "task": "text_generation",
            "preference": "fastest_eligible",
            "require_streaming": false
        })
    );
    let minimal = br#"{"type":"selection_trace_request","task":"text_generation"}"#;
    match decode_message(minimal).expect("decode minimal") {
        IpcMessage::SelectionTraceRequest(decoded) => {
            assert_eq!(decoded, request);
            assert_eq!(decoded.preference, DegradedModelPreference::FastestEligible);
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[test]
fn unknown_request_fields_are_refused() {
    let forged = br#"{"type":"selection_trace_request","task":"embedding","offers":[]}"#;
    assert!(decode_message(forged).is_err());
}

#[test]
fn response_tag_and_feature_name_are_stable() {
    assert_eq!(SELECTION_TRACE_FEATURE, "selection_trace_v1");
    let trace = json!({ "schema_version": 1, "advisory": true });
    let message = IpcMessage::SelectionTraceResponse(SelectionTraceResponse::new(trace.clone()));
    let value: Value = serde_json::from_slice(&encode_message(&message).unwrap()).unwrap();
    assert_eq!(
        value,
        json!({ "type": "selection_trace_response", "trace": trace })
    );
}
