use super::*;
use crate::ipc::protocol_structured::StructuredInferenceResponse;

const SCHEMA: &[u8] = br#"{"type":"object","properties":{"x":{"type":"integer"}},"required":["x"],"additionalProperties":false}"#;

#[test]
fn response_is_correlated_and_validated_before_return() {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    for (id, json, tokens, allowed) in [
        (1, r#"{"x":2}"#, 7, true),
        (2, r#"{"x":2}"#, 7, false),
        (1, r#"{"x":2,"x":3}"#, 7, false),
        (1, r#"{"x":"2"}"#, 7, false),
        (1, r#"{"x":2}"#, 9, false),
        (1, r#"{"x":2}"#, 0, false),
    ] {
        let message = IpcMessage::StructuredInferenceResponse(StructuredInferenceResponse {
            request_id: RequestId(id),
            outcome: StructuredOutcome::Complete {
                json: json.to_owned(),
                tokens_generated: tokens,
            },
        });
        let bytes = encode_message(&message).unwrap();
        assert_eq!(
            decode_reply(&bytes, RequestId(1), 8, &contract).is_ok(),
            allowed
        );
    }
}

#[test]
fn bounded_input_preserves_whitespace_and_rejects_overflow() {
    assert_eq!(read_bounded(&b" x\n"[..], 3).unwrap(), " x\n");
    assert!(read_bounded(&b"abcd"[..], 3).is_err());
    assert!(read_bounded(&[0xff][..], 3).is_err());
    assert!(read_bounded(&b""[..], 3).is_err());
}

#[test]
fn argument_modes_are_exclusive_and_limits_are_strict() {
    let base = ["--model", "m", "--schema", "s.json", "--stdin"];
    let parse = |extra: &[&str]| {
        let values: Vec<String> = base
            .iter()
            .chain(extra.iter())
            .map(|v| v.to_string())
            .collect();
        args::parse(&values)
    };
    assert!(parse(&[]).is_ok());
    for extra in [
        vec!["--stdin"],
        vec!["--prompt-file", "p.txt"],
        vec!["--timeout-ms", "0"],
        vec!["--timeout-ms", "300001"],
        vec!["--max-tokens", "4097"],
        vec!["--max-tokens", "+1"],
        vec!["--temperature", "NaN"],
        vec!["--stream"],
    ] {
        assert!(parse(&extra).is_err());
    }
}

#[test]
fn schema_and_toolset_sources_are_exclusive() {
    let to_args =
        |values: &[&str]| -> Vec<String> { values.iter().map(|v| v.to_string()).collect() };
    let toolset = to_args(&["--model", "m", "--toolset", "t.json", "--stdin"]);
    assert!(matches!(
        args::parse(&toolset).map(|a| a.schema),
        Ok(args::Schema::Toolset(_))
    ));
    for invalid in [
        to_args(&["--model", "m", "--schema", "s", "--toolset", "t", "--stdin"]),
        to_args(&["--model", "m", "--stdin"]),
        to_args(&["--model", "m", "--schema", "s"]),
        to_args(&["--schema", "s", "--stdin"]),
        to_args(&["--model", "m", "--model", "n", "--schema", "s", "--stdin"]),
        to_args(&["--model", "--schema", "s", "--stdin"]),
    ] {
        assert!(args::parse(&invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn handshake_refusals_never_echo_daemon_text() {
    let daemon = CliError::Protocol("authentication failed: secret-daemon-text".into());
    let redacted = redact_handshake(daemon).to_string();
    assert!(!redacted.contains("secret-daemon-text"), "{redacted}");
    assert!(matches!(
        redact_handshake(CliError::Timeout),
        CliError::Timeout
    ));
}

#[test]
fn only_canonical_budget_refusal_is_rendered_as_token_limit() {
    use crate::engine::structured::TOKEN_LIMIT;
    use crate::ipc::protocol::InferenceErrorCode::{Cancelled, ExecutionFailed};
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    for (code, reason, limit) in [
        (ExecutionFailed, TOKEN_LIMIT, true),
        (Cancelled, TOKEN_LIMIT, false),
        (ExecutionFailed, "private-worker-message", false),
    ] {
        let reply = StructuredInferenceResponse::error(RequestId(1), reason, code);
        let bytes = encode_message(&IpcMessage::StructuredInferenceResponse(reply)).unwrap();
        let error = decode_reply(&bytes, RequestId(1), 1, &contract).unwrap_err();
        let message = error.to_string();
        assert_eq!(message.contains("(TokenLimit)"), limit);
        assert!(!message.contains(reason));
    }
}
