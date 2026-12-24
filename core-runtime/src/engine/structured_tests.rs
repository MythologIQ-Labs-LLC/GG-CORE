use super::*;

const SCHEMA: &[u8] = br#"{"type":"object","properties":{"answer":{"type":"integer"},"kind":{"type":"string","enum":["ok","retry"]}},"required":["answer","kind"],"additionalProperties":false}"#;

#[test]
fn exact_contract_validates_and_grammar_is_deterministic() {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    assert!(contract
        .validate_output(br#"{"kind":"ok","answer":42}"#)
        .is_ok());
    // No whitespace around the root: after it closes only EOG is legal.
    assert!(contract.gbnf().starts_with("root ::= node-0\n"));
    assert!(contract.gbnf().contains(r#" "\"answer\"" "#));
    assert_eq!(
        contract.gbnf(),
        StructuredContract::compile(SCHEMA).unwrap().gbnf()
    );
}

#[test]
fn grammar_bounds_whitespace_and_has_no_negative_zero() {
    let gbnf = StructuredContract::compile(SCHEMA)
        .unwrap()
        .gbnf()
        .to_owned();
    assert!(
        gbnf.contains("ws ::= | \" \" | \"\\n\" [ \\t]{0,20}\n"),
        "{gbnf}"
    );
    assert!(
        !gbnf.contains("[ \\t\\n\\r]*"),
        "unbounded whitespace: {gbnf}"
    );
    assert!(gbnf.contains("json-integer ::= \"0\" | \"-\"? [1-9] [0-9]{0,17}\n"));
    assert!(!gbnf.contains("\"-\"? (\"0\""), "grammar must not admit -0");
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    let negative_zero = br#"{"answer":-0,"kind":"ok"}"#;
    assert_eq!(
        contract.validate_output(negative_zero).unwrap_err(),
        StructuredError::OutputMismatch
    );
    assert!(contract
        .validate_output(br#"{"answer":-7,"kind":"ok"}"#)
        .is_ok());
}

#[test]
fn rejects_ambiguous_incomplete_or_out_of_contract_output() {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    for output in [
        r#"{"kind":"ok","answer":1,"answer":2}"#,
        r#"{"kind":"ok","answer":1,"\u0061nswer":2}"#,
        r#"{"kind":"other","answer":1}"#,
        r#"{"kind":"ok"}"#,
        r#"{"kind":"ok","answer":1,"extra":true}"#,
        r#"{"kind":"ok","answer":1.0}"#,
        r#"{"kind":"ok","answer":1000000000000000000}"#,
        r#"{"kind":"ok","answer":1} false"#,
        r#"{"kind":"ok","answer":"#,
    ] {
        assert!(
            contract.validate_output(output.as_bytes()).is_err(),
            "{output}"
        );
    }
}

#[test]
fn rejects_schema_keywords_and_ambiguous_properties() {
    for schema in [
        r#"{"type":"object","type":"object","properties":{},"required":[],"additionalProperties":false}"#,
        r#"{"type":"object","properties":{},"required":[],"additionalProperties":true}"#,
        r#"{"type":"object","properties":{},"required":[]}"#,
        r#"{"type":"object","properties":{"x":{"type":"string","pattern":"a"}},"required":["x"],"additionalProperties":false}"#,
        r#"{"type":"object","properties":{"x":{"type":"string"}},"required":[],"additionalProperties":false}"#,
        r#"{"type":"object","properties":{"x":{"type":"string"},"y":{"type":"string"}},"required":["x","x"],"additionalProperties":false}"#,
        r#"{"type":"object","properties":{"x":{"type":"number"}},"required":["x"],"additionalProperties":false}"#,
    ] {
        assert!(
            StructuredContract::compile(schema.as_bytes()).is_err(),
            "{schema}"
        );
    }
}

#[test]
fn unary_parameters_require_a_deadline_and_bounded_tokens() {
    use crate::engine::InferenceParams;
    let ok = InferenceParams {
        timeout_ms: Some(1000),
        ..Default::default()
    };
    assert!(unary_params_ok(&ok));
    for params in [
        InferenceParams {
            stream: true,
            ..ok.clone()
        },
        InferenceParams {
            timeout_ms: None,
            ..ok.clone()
        },
        InferenceParams {
            max_tokens: 0,
            ..ok.clone()
        },
        InferenceParams {
            max_tokens: MAX_STRUCTURED_OUTPUT_TOKENS + 1,
            ..ok.clone()
        },
    ] {
        assert!(!unary_params_ok(&params));
    }
}
