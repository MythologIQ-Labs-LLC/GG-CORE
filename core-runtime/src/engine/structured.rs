//! Restricted JSON Schema contract for structured generation (#315).
//! Unsupported keywords fail closed; this is not a general Schema engine.

use serde_json::{Map, Value};
use std::collections::BTreeSet;
use thiserror::Error;

#[path = "structured_grammar.rs"]
mod grammar;
#[path = "structured_json.rs"]
mod json;
#[path = "structured_tool_intent.rs"]
mod tool_intent;
pub use tool_intent::{ToolIntent, ToolIntentContract};

pub const MAX_SCHEMA_BYTES: usize = 16_384;
pub const MAX_OUTPUT_BYTES: usize = 65_536;
/// The single output-token ceiling for structured generation (wire, queue,
/// engine admission and native decode all read this constant).
pub const MAX_STRUCTURED_OUTPUT_TOKENS: usize = 4096;
// Reserved refusal marker. Never substitute worker, prompt or model text.
pub(crate) const TOKEN_LIMIT: &str = "structured_output_token_limit";
const MAX_SCHEMA_DEPTH: usize = 6;
const MAX_SCHEMA_NODES: usize = 64;
const MAX_PROPERTIES: usize = 16;
const MAX_ENUM_VALUES: usize = 16;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StructuredError {
    #[error("schema exceeds byte limit")]
    SchemaTooLarge,
    #[error("invalid or ambiguous schema JSON")]
    InvalidSchemaJson,
    #[error("unsupported or invalid schema contract")]
    UnsupportedSchema,
    #[error("output exceeds byte limit")]
    OutputTooLarge,
    #[error("invalid or ambiguous output JSON")]
    InvalidOutputJson,
    #[error("output violates schema contract")]
    OutputMismatch,
}

#[derive(Debug)]
pub(super) enum Node {
    Object(Vec<(String, Node)>),
    Choice(Vec<Node>),
    String(Option<Vec<String>>),
    Integer,
    Boolean,
    Null,
    Array(Box<Node>),
}

/// Immutable, validated schema and grammar. No arbitrary GBNF input.
#[derive(Debug)]
pub struct StructuredContract {
    root: Node,
    grammar: String,
}

impl StructuredContract {
    pub fn compile(schema: &[u8]) -> Result<Self, StructuredError> {
        if schema.len() > MAX_SCHEMA_BYTES {
            return Err(StructuredError::SchemaTooLarge);
        }
        let value = json::parse(schema).map_err(|_| StructuredError::InvalidSchemaJson)?;
        let root = if value.get("oneOf").is_some() {
            tool_intent::parse_choice(&value)?
        } else {
            let root = parse_node(&value, 0, &mut 0)?;
            if !matches!(root, Node::Object(_)) {
                return Err(StructuredError::UnsupportedSchema);
            }
            root
        };
        let grammar = grammar::compile(&root);
        Ok(Self { root, grammar })
    }

    pub fn gbnf(&self) -> &str {
        &self.grammar
    }

    /// Validate complete output after canonical egress processing.
    /// Does not itself sanitize, admit requests, or prove generation finished.
    pub fn validate_output(&self, output: &[u8]) -> Result<Value, StructuredError> {
        if output.len() > MAX_OUTPUT_BYTES {
            return Err(StructuredError::OutputTooLarge);
        }
        let value = json::parse(output).map_err(|_| StructuredError::InvalidOutputJson)?;
        if !self.root.matches(&value) {
            return Err(StructuredError::OutputMismatch);
        }
        Ok(value)
    }
}

/// Structured work is unary, deadline-bound and output-token bounded.
pub(crate) fn unary_params_ok(params: &crate::engine::InferenceParams) -> bool {
    !params.stream
        && params.timeout_ms.is_some()
        && (1..=MAX_STRUCTURED_OUTPUT_TOKENS).contains(&params.max_tokens)
}

fn parse_node(value: &Value, depth: usize, count: &mut usize) -> Result<Node, StructuredError> {
    use StructuredError::UnsupportedSchema as Invalid;
    *count += 1;
    if depth > MAX_SCHEMA_DEPTH || *count > MAX_SCHEMA_NODES {
        return Err(Invalid);
    }
    let obj = value.as_object().ok_or(Invalid)?;
    match obj.get("type").and_then(Value::as_str) {
        Some("object") => parse_object(obj, depth, count),
        Some("string") if keys_are(obj, &["type", "enum"]) => {
            let values = obj.get("enum").map(parse_enum).transpose()?;
            Ok(Node::String(values))
        }
        Some("integer") if keys_are(obj, &["type"]) => Ok(Node::Integer),
        Some("boolean") if keys_are(obj, &["type"]) => Ok(Node::Boolean),
        Some("null") if keys_are(obj, &["type"]) => Ok(Node::Null),
        Some("array") if keys_are(obj, &["type", "items"]) => {
            let child = parse_node(obj.get("items").ok_or(Invalid)?, depth + 1, count)?;
            Ok(Node::Array(Box::new(child)))
        }
        _ => Err(Invalid),
    }
}

fn keys_are(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|key| allowed.contains(&key.as_str()))
}

const OBJECT_KEYWORDS: &[&str] = &["type", "properties", "required", "additionalProperties"];

/// The closed-object shape: only these keywords, `additionalProperties:
/// false`, at most `MAX_PROPERTIES`, and `required` naming each property once.
fn closed_object(obj: &Map<String, Value>) -> Result<&Map<String, Value>, StructuredError> {
    use StructuredError::UnsupportedSchema as Invalid;
    let closed = obj.get("additionalProperties") == Some(&Value::Bool(false));
    if !keys_are(obj, OBJECT_KEYWORDS) || !closed {
        return Err(Invalid);
    }
    let properties = obj
        .get("properties")
        .and_then(Value::as_object)
        .ok_or(Invalid)?;
    let required = obj
        .get("required")
        .and_then(Value::as_array)
        .ok_or(Invalid)?;
    if properties.len() > MAX_PROPERTIES || required.len() != properties.len() {
        return Err(Invalid);
    }
    let names: BTreeSet<&str> = required
        .iter()
        .map(|v| v.as_str().ok_or(Invalid))
        .collect::<Result<_, _>>()?;
    let all_required = names.len() == properties.len()
        && properties.keys().all(|name| names.contains(name.as_str()));
    if !all_required {
        return Err(Invalid);
    }
    Ok(properties)
}

fn parse_object(
    obj: &Map<String, Value>,
    depth: usize,
    count: &mut usize,
) -> Result<Node, StructuredError> {
    let mut fields = Vec::new();
    for (name, value) in closed_object(obj)? {
        if !safe_name(name) {
            return Err(StructuredError::UnsupportedSchema);
        }
        fields.push((name.clone(), parse_node(value, depth + 1, count)?));
    }
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Node::Object(fields))
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn parse_enum(value: &Value) -> Result<Vec<String>, StructuredError> {
    use StructuredError::UnsupportedSchema as Invalid;
    let list = value.as_array().ok_or(Invalid)?;
    if list.is_empty() || list.len() > MAX_ENUM_VALUES {
        return Err(Invalid);
    }
    let mut values = BTreeSet::new();
    for item in list {
        let text = item.as_str().ok_or(Invalid)?;
        if !safe_name(text) || !values.insert(text.to_owned()) {
            return Err(Invalid);
        }
    }
    Ok(values.into_iter().collect())
}

impl Node {
    fn matches(&self, value: &Value) -> bool {
        match self {
            Self::Choice(branches) => branches.iter().any(|branch| branch.matches(value)),
            Self::Object(fields) => value.as_object().is_some_and(|obj| {
                obj.len() == fields.len()
                    && fields
                        .iter()
                        .all(|(key, node)| obj.get(key).is_some_and(|value| node.matches(value)))
            }),
            Self::String(None) => value.is_string(),
            Self::String(Some(values)) => value
                .as_str()
                .is_some_and(|v| values.iter().any(|allowed| allowed == v)),
            Self::Integer => value
                .as_i64()
                .is_some_and(|v| v.unsigned_abs() <= 999_999_999_999_999_999),
            Self::Boolean => value.is_boolean(),
            Self::Null => value.is_null(),
            Self::Array(item) => value
                .as_array()
                .is_some_and(|values| values.iter().all(|v| item.matches(v))),
        }
    }
}

#[cfg(test)]
#[path = "structured_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "structured_limits_tests.rs"]
mod limits_tests;
