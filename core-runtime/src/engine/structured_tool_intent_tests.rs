use super::*;

const MANIFEST: &[u8] = br#"{
  "schema_version":1,
  "tools":[
    {"name":"lookup","arguments":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}},
    {"name":"count","arguments":{"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}}
  ]
}"#;

#[test]
fn choices_bind_each_tool_to_its_own_arguments() {
    let contract = ToolIntentContract::compile(MANIFEST).unwrap();
    assert_eq!(
        contract.validate_output(br#"{"tool":"none"}"#).unwrap(),
        ToolIntent::None
    );
    let valid = contract
        .validate_output(br#"{"arguments":{"query":"hello"},"tool":"lookup"}"#)
        .unwrap();
    assert!(matches!(valid, ToolIntent::Proposed { tool, .. } if tool == "lookup"));
    assert!(contract
        .validate_output(br#"{"tool":"count","arguments":{"n":1}}"#)
        .is_ok());
    for invalid in [
        r#"{"tool":"lookup","arguments":{"n":1}}"#,
        r#"{"tool":"count","arguments":{"query":"hello"}}"#,
        r#"{"tool":"unlisted","arguments":{}}"#,
        r#"{"tool":"none","arguments":{}}"#,
        r#"{"tool":"lookup","arguments":{"query":"hello"},"execute":true}"#,
        r#"{"tool":"lookup","tool":"count","arguments":{"n":1}}"#,
        r#"{"tool":"count","arguments":{"n":1,"\u006e":2}}"#,
        r#"{"tool":"count","arguments":{"n":1}} {}"#,
    ] {
        assert!(contract.validate_output(invalid.as_bytes()).is_err());
    }
}

#[test]
fn manifest_and_wire_union_fail_closed() {
    let text = std::str::from_utf8(MANIFEST).unwrap();
    for invalid in [
        text.replace("\"count\"", "\"lookup\""),
        text.replace("\"count\"", "\"none\""),
        text.replace("\"count\"", "\"COUNT\""),
        text.replace(
            "\"schema_version\":1",
            "\"schema_version\":1,\"schema_version\":1",
        ),
        text.replace(
            "\"additionalProperties\":false",
            "\"additionalProperties\":true",
        ),
    ] {
        assert!(ToolIntentContract::compile(invalid.as_bytes()).is_err());
    }
    let contract = ToolIntentContract::compile(MANIFEST).unwrap();
    let wire = StructuredContract::compile(contract.schema_json().as_bytes()).unwrap();
    assert!(wire.validate_output(br#"{"tool":"none"}"#).is_ok());
    assert!(wire.gbnf().contains("node-1 | node-3"));
    assert!(
        StructuredContract::compile(br#"{"oneOf":[{"type":"string"},{"type":"integer"}]}"#)
            .is_err()
    );
    let mut value: Value = serde_json::from_str(contract.schema_json()).unwrap();
    value["oneOf"].as_array_mut().unwrap().remove(0);
    assert!(StructuredContract::compile(&serde_json::to_vec(&value).unwrap()).is_err());
}
