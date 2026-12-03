//! Wire-format tests for `structured_inference_request` / `_response` (#315):
//! exact field sets, the `status` tag, the exclusive refused shape and the
//! request limits checked before any schema compilation or queueing.

use super::*;
use crate::ipc::protocol::{decode_message, encode_message, IpcMessage};

fn decode(json: &str) -> Result<IpcMessage, String> {
    decode_message(json.as_bytes()).map_err(|e| e.to_string())
}

const SCHEMA: &str = r#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

fn request_json(parameters: &str, extra: &str) -> String {
    let schema = serde_json::to_string(SCHEMA).unwrap();
    format!(
        r#"{{"type":"structured_inference_request","request_id":11,"model_id":"m","prompt":"p","schema_json":{schema},"parameters":{parameters}{extra}}}"#
    )
}

const PARAMETERS: &str =
    r#"{"max_tokens":32,"temperature":0.5,"top_p":0.9,"top_k":40,"timeout_ms":1000}"#;

fn request() -> StructuredInferenceRequest {
    let IpcMessage::StructuredInferenceRequest(request) =
        decode(&request_json(PARAMETERS, "")).unwrap()
    else {
        panic!("wrong message type");
    };
    request
}

#[test]
fn request_round_trips_with_schema_as_json_text() {
    let request = request();
    assert_eq!(request.request_id, RequestId(11));
    assert_eq!(
        request.schema_json, SCHEMA,
        "schema stays text, not a Value"
    );
    assert_eq!(request.parameters.max_tokens, 32);
    let bytes = encode_message(&IpcMessage::StructuredInferenceRequest(request)).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains(r#""type":"structured_inference_request""#));
    assert!(
        text.contains(r#""schema_json":"{\"type\":\"object\""#),
        "{text}"
    );
}

#[test]
fn unknown_missing_or_streaming_fields_fail_closed() {
    let with_stream = r#"{"max_tokens":32,"temperature":0.5,"top_p":0.9,"top_k":40,"timeout_ms":1000,"stream":true}"#;
    let without_deadline = r#"{"max_tokens":32,"temperature":0.5,"top_p":0.9,"top_k":40}"#;
    for json in [
        request_json(PARAMETERS, r#","grammar":"root ::= x""#),
        request_json(with_stream, ""),
        request_json(without_deadline, ""),
        request_json(r#"{"max_tokens":32}"#, ""),
        request_json(r#"null"#, ""),
    ] {
        assert!(decode(&json).is_err(), "{json}");
    }
}

#[test]
fn response_outcomes_use_the_status_tag_and_are_exclusive() {
    let complete = r#"{"type":"structured_inference_response","request_id":3,"outcome":{"status":"complete","json":"{\"x\":1}","tokens_generated":2}}"#;
    let IpcMessage::StructuredInferenceResponse(response) = decode(complete).unwrap() else {
        panic!("wrong message type");
    };
    assert!(matches!(
        response.outcome,
        StructuredOutcome::Complete { ref json, tokens_generated: 2 } if json == r#"{"x":1}"#
    ));
    let refused = r#"{"type":"structured_inference_response","request_id":3,"outcome":{"status":"refused","error":"Request cancelled","error_code":"cancelled"}}"#;
    let IpcMessage::StructuredInferenceResponse(response) = decode(refused).unwrap() else {
        panic!("wrong message type");
    };
    assert!(matches!(
        response.outcome,
        StructuredOutcome::Refused {
            error_code: InferenceErrorCode::Cancelled,
            ..
        }
    ));
    for invalid in [
        r#"{"status":"refused","error":"x","error_code":"cancelled","json":"{}"}"#,
        r#"{"status":"complete","json":"{}","tokens_generated":1,"error":"x"}"#,
        r#"{"status":"partial","json":"{"}"#,
        r#"{"json":"{}","tokens_generated":1}"#,
    ] {
        let json = format!(
            r#"{{"type":"structured_inference_response","request_id":3,"outcome":{invalid}}}"#
        );
        assert!(decode(&json).is_err(), "{json}");
    }
}

#[test]
fn refused_response_encodes_without_any_result_field() {
    let response = StructuredInferenceResponse::error(
        RequestId(4),
        "structured execution refused",
        InferenceErrorCode::AdmissionRejected,
    );
    let bytes = encode_message(&IpcMessage::StructuredInferenceResponse(response)).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value["outcome"],
        serde_json::json!({
            "status": "refused",
            "error": "structured execution refused",
            "error_code": "admission_rejected"
        })
    );
}

#[test]
fn request_limits_are_checked_before_compilation() {
    assert!(request().validate().is_ok());
    let mutations: [fn(&mut StructuredInferenceRequest); 9] = [
        |r| r.parameters.timeout_ms = 0,
        |r| r.parameters.timeout_ms = MAX_STRUCTURED_TIMEOUT_MS + 1,
        |r| r.parameters.max_tokens = 0,
        |r| r.parameters.max_tokens = MAX_STRUCTURED_TOKENS + 1,
        |r| r.parameters.top_k = i32::MAX as usize + 1,
        |r| r.model_id.clear(),
        |r| r.model_id = "m\u{7}".into(),
        |r| r.schema_json = " ".repeat(MAX_SCHEMA_BYTES + 1),
        |r| r.schema_json = r#"{"type":"string"}"#.into(),
    ];
    for mutate in mutations {
        let mut request = request();
        mutate(&mut request);
        assert!(request.validate().is_err());
    }
}

#[test]
fn validated_parameters_are_unary_and_deadline_bound() {
    let (params, _contract) = request().validate().unwrap();
    assert!(!params.stream);
    assert_eq!(params.timeout_ms, Some(1000));
    assert!(crate::engine::structured::unary_params_ok(&params));
}

#[test]
fn complete_constructor_refuses_out_of_contract_worker_results() {
    let id = RequestId(5);
    let ok = StructuredInferenceResponse::complete(id, r#"{"x":1}"#.into(), 1);
    assert!(matches!(ok.outcome, StructuredOutcome::Complete { .. }));
    for (json, tokens) in [
        (String::new(), 1),
        (r#"{"x":1}"#.to_string(), 0),
        (r#"{"x":1}"#.to_string(), MAX_STRUCTURED_TOKENS + 1),
        ("1".repeat(MAX_OUTPUT_BYTES + 1), 1),
    ] {
        let response = StructuredInferenceResponse::complete(id, json, tokens);
        assert!(matches!(
            response.outcome,
            StructuredOutcome::Refused { .. }
        ));
    }
}

#[test]
fn debug_output_never_contains_prompt_or_schema() {
    let mut request = request();
    request.prompt = "secret prompt text".into();
    let debug = format!("{request:?}");
    assert!(!debug.contains("secret prompt text") && !debug.contains("properties"));
    let response = StructuredInferenceResponse::complete(RequestId(1), r#"{"x":9}"#.into(), 1);
    assert!(!format!("{response:?}").contains("\"x\""));
}
