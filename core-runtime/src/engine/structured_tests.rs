use super::*;

const SCHEMA: &[u8] = br#"{"type":"object","properties":{"answer":{"type":"integer"},"kind":{"type":"string","enum":["ok","retry"]}},"required":["answer","kind"],"additionalProperties":false}"#;

#[test]
fn exact_contract_validates_and_grammar_is_deterministic() {
    let contract = StructuredContract::compile(SCHEMA).unwrap();
    assert!(contract
        .validate_output(br#"{"kind":"ok","answer":42}"#)
        .is_ok());
    assert!(contract.gbnf().starts_with("root ::= ws node-0 ws\n"));
    assert!(contract.gbnf().contains(r#" "\"answer\"" "#));
    assert_eq!(
        contract.gbnf(),
        StructuredContract::compile(SCHEMA).unwrap().gbnf()
    );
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
        r#"{"type":"object","properties":{"x":{"type":"string","pattern":"a"}},"required":["x"],"additionalProperties":false}"#,
        r#"{"type":"object","properties":{"x":{"type":"string"}},"required":[],"additionalProperties":false}"#,
    ] {
        assert!(
            StructuredContract::compile(schema.as_bytes()).is_err(),
            "{schema}"
        );
    }
}
