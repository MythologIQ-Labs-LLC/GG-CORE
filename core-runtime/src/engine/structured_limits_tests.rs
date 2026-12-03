//! Restricted schema contract limits (#315): depth, nodes, properties, enum
//! members, byte caps, safe names, closed-object root and array entries.

use super::*;

fn object(properties: &[(String, String)]) -> String {
    let fields: Vec<String> = properties
        .iter()
        .map(|(name, node)| format!(r#""{name}":{node}"#))
        .collect();
    let required: Vec<String> = properties
        .iter()
        .map(|(n, _)| format!(r#""{n}""#))
        .collect();
    format!(
        r#"{{"type":"object","properties":{{{}}},"required":[{}],"additionalProperties":false}}"#,
        fields.join(","),
        required.join(",")
    )
}

fn integers(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|i| (format!("f{i}"), r#"{"type":"integer"}"#.to_string()))
        .collect()
}

fn compile(schema: &str) -> Result<StructuredContract, StructuredError> {
    StructuredContract::compile(schema.as_bytes())
}

/// `depth` nested objects around `leaf` (which sits at schema depth `depth`).
fn nested_around(depth: usize, leaf: &str) -> String {
    let mut node = leaf.to_string();
    for _ in 0..depth {
        node = object(&[("a".to_string(), node)]);
    }
    node
}

fn nested(depth: usize) -> String {
    nested_around(depth, r#"{"type":"integer"}"#)
}

#[test]
fn schema_depth_is_limited_to_six() {
    assert!(compile(&nested(MAX_SCHEMA_DEPTH)).is_ok());
    assert_eq!(
        compile(&nested(MAX_SCHEMA_DEPTH + 1)).unwrap_err(),
        StructuredError::UnsupportedSchema
    );
    // Array items are one level below their array.
    let array = r#"{"type":"array","items":{"type":"integer"}}"#;
    assert!(compile(&nested_around(MAX_SCHEMA_DEPTH - 1, array)).is_ok());
    assert!(compile(&nested_around(MAX_SCHEMA_DEPTH, array)).is_err());
}

#[test]
fn schema_node_count_is_limited_to_sixty_four() {
    // Root + 16 objects + 16 * 2 leaves = 49 nodes; with 3 leaves, 65.
    let children = |leaves: usize| -> Vec<(String, String)> {
        (0..MAX_PROPERTIES)
            .map(|i| (format!("o{i}"), object(&integers(leaves))))
            .collect()
    };
    assert!(compile(&object(&children(2))).is_ok());
    assert_eq!(
        compile(&object(&children(3))).unwrap_err(),
        StructuredError::UnsupportedSchema
    );
}

#[test]
fn properties_and_enum_members_are_limited_to_sixteen() {
    assert!(compile(&object(&integers(MAX_PROPERTIES))).is_ok());
    assert!(compile(&object(&integers(MAX_PROPERTIES + 1))).is_err());
    let members = |count: usize| -> String {
        let values: Vec<String> = (0..count).map(|i| format!(r#""v{i}""#)).collect();
        let node = format!(r#"{{"type":"string","enum":[{}]}}"#, values.join(","));
        object(&[("e".to_string(), node)])
    };
    assert!(compile(&members(MAX_ENUM_VALUES)).is_ok());
    assert!(compile(&members(MAX_ENUM_VALUES + 1)).is_err());
    assert!(compile(&members(0)).is_err(), "an empty enum is refused");
}

#[test]
fn byte_limits_have_their_own_errors() {
    let schema = vec![b' '; MAX_SCHEMA_BYTES + 1];
    assert_eq!(
        StructuredContract::compile(&schema).unwrap_err(),
        StructuredError::SchemaTooLarge
    );
    let contract = compile(&object(&integers(1))).unwrap();
    let output = vec![b' '; MAX_OUTPUT_BYTES + 1];
    assert_eq!(
        contract.validate_output(&output).unwrap_err(),
        StructuredError::OutputTooLarge
    );
}

#[test]
fn unsafe_property_names_and_enum_literals_are_refused() {
    let long = "a".repeat(65);
    for name in ["a b", "a\\\"b", "\\u00e9", "", "a.b", "a/b", long.as_str()] {
        let schema = object(&[(name.to_string(), r#"{"type":"integer"}"#.to_string())]);
        assert!(compile(&schema).is_err(), "property name {name:?}");
    }
    for literal in ["a b", "a\\\"b", "\\n", "", "x\\\\y", long.as_str()] {
        let node = format!(r#"{{"type":"string","enum":["{literal}"]}}"#);
        let schema = object(&[("e".to_string(), node)]);
        assert!(compile(&schema).is_err(), "enum literal {literal:?}");
    }
    let duplicate = r#"{"type":"string","enum":["a","a"]}"#.to_string();
    assert!(compile(&object(&[("e".to_string(), duplicate)])).is_err());
}

#[test]
fn the_root_must_be_a_closed_object() {
    for schema in [
        r#"{"type":"string"}"#,
        r#"{"type":"integer"}"#,
        r#"{"type":"array","items":{"type":"integer"}}"#,
        r#"[]"#,
        r#""object""#,
        r#"null"#,
    ] {
        assert_eq!(
            compile(schema).unwrap_err(),
            StructuredError::UnsupportedSchema,
            "{schema}"
        );
    }
}

#[test]
fn arrays_hold_at_most_256_entries_in_grammar_and_validator() {
    let array = r#"{"type":"array","items":{"type":"integer"}}"#.to_string();
    let contract = compile(&object(&[("a".to_string(), array)])).unwrap();
    assert!(contract.gbnf().contains("{0,255}"), "{}", contract.gbnf());
    let document =
        |count: usize| -> String { format!(r#"{{"a":[{}]}}"#, vec!["1"; count].join(",")) };
    assert!(contract.validate_output(document(256).as_bytes()).is_ok());
    assert_eq!(
        contract
            .validate_output(document(257).as_bytes())
            .unwrap_err(),
        StructuredError::InvalidOutputJson
    );
}
