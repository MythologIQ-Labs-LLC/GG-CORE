//! External-crate baselines for the additive structured inference frames and
//! data-only tool intent (#315). Not installed-product acceptance and not a
//! claim that grammar-constrained generation is qualified on any model.

use gg_core::cli::{CliError, CliIpcClient};
use gg_core::engine::structured::{
    StructuredContract, StructuredError, ToolIntent, ToolIntentContract, MAX_OUTPUT_BYTES,
    MAX_SCHEMA_BYTES, MAX_STRUCTURED_OUTPUT_TOKENS,
};
use gg_core::ipc::protocol::RequestId;
use gg_core::ipc::protocol::{decode_message, encode_message, InferenceErrorCode, IpcMessage};
use gg_core::ipc::protocol_structured::{
    StructuredInferenceRequest, StructuredInferenceResponse, StructuredOutcome,
    StructuredParameters, MAX_STRUCTURED_TIMEOUT_MS, MAX_STRUCTURED_TOKENS,
    STRUCTURED_INFERENCE_FEATURE, TOOL_INTENT_FEATURE,
};
use serde_json::{json, Value};

const SCHEMA: &str = r#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

#[test]
fn structured_feature_names_and_limits_are_stable() {
    assert_eq!(STRUCTURED_INFERENCE_FEATURE, "structured_inference_v1");
    assert_eq!(TOOL_INTENT_FEATURE, "tool_intent_v1");
    assert_eq!(MAX_STRUCTURED_TOKENS, 4096);
    assert_eq!(MAX_STRUCTURED_TOKENS, MAX_STRUCTURED_OUTPUT_TOKENS);
    assert_eq!(MAX_STRUCTURED_TIMEOUT_MS, 300_000);
    assert_eq!((MAX_SCHEMA_BYTES, MAX_OUTPUT_BYTES), (16_384, 65_536));
}

#[test]
fn structured_request_retains_its_wire_shape() {
    let message = IpcMessage::StructuredInferenceRequest(StructuredInferenceRequest {
        request_id: RequestId(31),
        model_id: "qwen".into(),
        prompt: "Reply with JSON".into(),
        schema_json: SCHEMA.into(),
        parameters: StructuredParameters {
            max_tokens: 64,
            temperature: 0.5,
            top_p: 0.9,
            top_k: 40,
            timeout_ms: 30_000,
        },
    });
    let bytes = encode_message(&message).expect("encode structured request");
    let value: Value = serde_json::from_slice(&bytes).expect("parse structured request");
    assert_eq!(
        value,
        json!({
            "type": "structured_inference_request",
            "request_id": 31,
            "model_id": "qwen",
            "prompt": "Reply with JSON",
            "schema_json": SCHEMA,
            "parameters": {"max_tokens": 64, "temperature": 0.5, "top_p": 0.9, "top_k": 40, "timeout_ms": 30000}
        })
    );
    let IpcMessage::StructuredInferenceRequest(request) = decode_message(&bytes).unwrap() else {
        panic!("structured request must decode as itself");
    };
    assert!(request.validate().is_ok());
}

#[test]
fn structured_response_outcomes_are_tagged_and_exclusive() {
    let complete = StructuredInferenceResponse {
        request_id: RequestId(31),
        outcome: StructuredOutcome::Complete {
            json: r#"{"x":1}"#.into(),
            tokens_generated: 4,
        },
    };
    let bytes = encode_message(&IpcMessage::StructuredInferenceResponse(complete)).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value["outcome"],
        json!({"status": "complete", "json": "{\"x\":1}", "tokens_generated": 4})
    );
    let refused = br#"{"type":"structured_inference_response","request_id":31,"outcome":{"status":"refused","error":"Request cancelled","error_code":"cancelled"}}"#;
    let IpcMessage::StructuredInferenceResponse(response) = decode_message(refused).unwrap() else {
        panic!("structured response must decode as itself");
    };
    assert!(matches!(
        response.outcome,
        StructuredOutcome::Refused {
            error_code: InferenceErrorCode::Cancelled,
            ..
        }
    ));
    let mixed = br#"{"type":"structured_inference_response","request_id":31,"outcome":{"status":"refused","error":"x","error_code":"cancelled","json":"{}"}}"#;
    assert!(
        decode_message(mixed).is_err(),
        "a refusal never carries output"
    );
}

#[test]
fn schema_contract_is_usable_offline_by_an_external_crate() {
    let contract = StructuredContract::compile(SCHEMA.as_bytes()).expect("supported schema");
    assert!(contract.gbnf().starts_with("root ::= "));
    assert!(contract.validate_output(br#"{"x":7}"#).is_ok());
    assert_eq!(
        contract.validate_output(br#"{"x":7,"x":8}"#).unwrap_err(),
        StructuredError::InvalidOutputJson
    );
    assert_eq!(
        StructuredContract::compile(br#"{"type":"string"}"#).unwrap_err(),
        StructuredError::UnsupportedSchema
    );
}

#[test]
fn tool_intent_is_typed_data_and_the_client_returns_it() {
    let manifest = br#"{"schema_version":1,"tools":[{"name":"lookup","arguments":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}}]}"#;
    let toolset = ToolIntentContract::compile(manifest).expect("supported toolset");
    let proposal = toolset
        .validate_output(br#"{"tool":"lookup","arguments":{"query":"weather"}}"#)
        .expect("valid proposal");
    let ToolIntent::Proposed { tool, arguments } = proposal else {
        panic!("expected a proposal");
    };
    assert_eq!(
        (tool.as_str(), &arguments["query"]),
        ("lookup", &json!("weather"))
    );
    assert_eq!(
        toolset.validate_output(br#"{"tool":"none"}"#).unwrap(),
        ToolIntent::None
    );
    // The Rust client hands back the validated typed intent with the text.
    async fn bind(
        client: &CliIpcClient,
        request: StructuredInferenceRequest,
        toolset: &ToolIntentContract,
    ) -> Result<(ToolIntent, String, usize), CliError> {
        client.send_tool_intent(request, toolset).await
    }
    let _ = bind;
}
