//! Closed, host-defined tool proposals. No registry lookup, invocation,
//! credentials, callbacks, network access or permission is represented.

use super::{json, parse_node, Node, StructuredContract, StructuredError, MAX_SCHEMA_BYTES};
use serde_json::{json as value_json, Map, Value};
use std::collections::BTreeSet;

const MAX_TOOLS: usize = 8;
const NONE: &str = "none";

/// A validated suggestion, never an execution decision.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolIntent {
    None,
    Proposed {
        tool: String,
        arguments: Map<String, Value>,
    },
}

pub struct ToolIntentContract {
    schema_json: String,
    contract: StructuredContract,
}

impl ToolIntentContract {
    /// Strict manifest: schema_version 1 and a bounded array of named tools
    /// with individual closed object argument schemas. No free-form grammar.
    pub fn compile(manifest: &[u8]) -> Result<Self, StructuredError> {
        if manifest.len() > MAX_SCHEMA_BYTES {
            return Err(StructuredError::SchemaTooLarge);
        }
        let value = json::parse(manifest).map_err(|_| StructuredError::InvalidSchemaJson)?;
        let obj = value.as_object().ok_or(invalid())?;
        if obj.len() != 2 || obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err(invalid());
        }
        let tools = obj
            .get("tools")
            .and_then(Value::as_array)
            .ok_or(invalid())?;
        if tools.is_empty() || tools.len() > MAX_TOOLS {
            return Err(invalid());
        }
        let mut names = BTreeSet::new();
        let mut branches = vec![branch(NONE, None)];
        for tool in tools {
            let tool = tool.as_object().ok_or(invalid())?;
            if tool.len() != 2 {
                return Err(invalid());
            }
            let name = tool.get("name").and_then(Value::as_str).ok_or(invalid())?;
            if name == NONE || !valid_name(name) || !names.insert(name) {
                return Err(invalid());
            }
            let arguments = tool.get("arguments").ok_or(invalid())?;
            branches.push(branch(name, Some(arguments.clone())));
        }
        let schema_json =
            serde_json::to_string(&value_json!({"oneOf": branches})).map_err(|_| invalid())?;
        // Reuse the very same compiler and all aggregate bounds that the
        // daemon applies to the wire schema, including nested node counts.
        let contract = StructuredContract::compile(schema_json.as_bytes())?;
        Ok(Self {
            schema_json,
            contract,
        })
    }

    pub fn schema_json(&self) -> &str {
        &self.schema_json
    }

    pub fn validate_output(&self, bytes: &[u8]) -> Result<ToolIntent, StructuredError> {
        let value = self.contract.validate_output(bytes)?;
        let mut obj = match value {
            Value::Object(obj) => obj,
            _ => return Err(StructuredError::OutputMismatch),
        };
        let tool = match obj.remove("tool") {
            Some(Value::String(tool)) => tool,
            _ => return Err(StructuredError::OutputMismatch),
        };
        if tool == NONE && obj.is_empty() {
            return Ok(ToolIntent::None);
        }
        match obj.remove("arguments") {
            Some(Value::Object(arguments)) if tool != NONE && obj.is_empty() => {
                Ok(ToolIntent::Proposed { tool, arguments })
            }
            _ => Err(StructuredError::OutputMismatch),
        }
    }
}

fn invalid() -> StructuredError {
    StructuredError::UnsupportedSchema
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn branch(name: &str, arguments: Option<Value>) -> Value {
    let mut properties = Map::new();
    properties.insert("tool".into(), value_json!({"type":"string", "enum":[name]}));
    let mut required = vec!["tool"];
    if let Some(arguments) = arguments {
        properties.insert("arguments".into(), arguments);
        required.push("arguments");
    }
    value_json!({
        "type":"object", "properties":properties,
        "required":required, "additionalProperties":false
    })
}

/// The only supported union form: root oneOf with disjoint singleton tool
/// discriminators. Require an explicit no-tool branch. Parse every branch
/// using the normal schema parser; no nested or general-purpose unions.
pub(super) fn parse_choice(value: &Value) -> Result<Node, StructuredError> {
    let obj = value.as_object().ok_or(invalid())?;
    let choices = obj
        .get("oneOf")
        .and_then(Value::as_array)
        .ok_or(invalid())?;
    if obj.len() != 1 || !(2..=MAX_TOOLS + 1).contains(&choices.len()) {
        return Err(invalid());
    }
    let mut count = 1;
    let mut names = BTreeSet::new();
    let mut branches = Vec::new();
    for choice in choices {
        let mut node = parse_node(choice, 1, &mut count)?;
        let Node::Object(fields) = &mut node else {
            return Err(invalid());
        };
        if !names.insert(branch_name(fields)?) {
            return Err(invalid());
        }
        // Emit the discriminator first, so native grammar can eliminate
        // other alternatives before the model generates arguments.
        fields.sort_by_key(|(key, _)| key != "tool");
        branches.push(node);
    }
    if !names.contains(NONE) {
        return Err(invalid());
    }
    Ok(Node::Choice(branches))
}

/// A branch is exactly `{"tool": <singleton enum>}` for the no-tool case, or
/// that plus an object `arguments` for a named tool. Returns the name.
fn branch_name(fields: &[(String, Node)]) -> Result<String, StructuredError> {
    let name = match fields.iter().find(|(key, _)| key == "tool") {
        Some((_, Node::String(Some(values)))) if values.len() == 1 => values[0].clone(),
        _ => return Err(invalid()),
    };
    let has_arguments = fields
        .iter()
        .any(|(key, node)| key == "arguments" && matches!(node, Node::Object(_)));
    let shape = if name == NONE {
        fields.len() == 1
    } else {
        fields.len() == 2 && has_arguments
    };
    if !valid_name(&name) || !shape {
        return Err(invalid());
    }
    Ok(name)
}

#[cfg(test)]
#[path = "structured_tool_intent_tests.rs"]
mod tests;
