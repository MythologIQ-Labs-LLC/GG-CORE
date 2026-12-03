//! Compile only validated schema nodes into deterministic GBNF.
//! Object keys and enum literals were restricted to safe ASCII by the parser.

use super::Node;

pub(super) fn compile(root: &Node) -> String {
    let mut rules = Vec::new();
    let entry = rule(root, &mut rules);
    let mut output = format!("root ::= ws {entry} ws\n");
    for (index, body) in rules.iter().enumerate() {
        output.push_str(&format!("node-{index} ::= {body}\n"));
    }
    output.push_str(BASE);
    output
}

fn literal(text: &str) -> String {
    // GBNF terminal containing a quoted JSON property or enum value.
    format!(r#""\"{text}\"""#)
}

fn rule(node: &Node, rules: &mut Vec<String>) -> String {
    let index = rules.len();
    rules.push(String::new());
    let body = match node {
        Node::Choice(branches) => branches
            .iter()
            .map(|branch| rule(branch, rules))
            .collect::<Vec<_>>()
            .join(" | "),
        Node::Object(fields) if fields.is_empty() => r#""{" ws "}""#.to_owned(),
        Node::Object(fields) => {
            let parts: Vec<_> = fields
                .iter()
                .map(|(key, node)| format!(r#"{} ws ":" ws {}"#, literal(key), rule(node, rules)))
                .collect();
            format!(r#""{{" ws {} ws "}}""#, parts.join(r#" ws "," ws "#))
        }
        Node::String(None) => "json-string".to_owned(),
        Node::String(Some(values)) => values
            .iter()
            .map(|v| literal(v))
            .collect::<Vec<_>>()
            .join(" | "),
        Node::Integer => "json-integer".to_owned(),
        Node::Boolean => r#""true" | "false""#.to_owned(),
        Node::Null => r#""null""#.to_owned(),
        Node::Array(item) => {
            let child = rule(item, rules);
            format!(r#""[" ws ({child} ws ("," ws {child} ws)*)? "]""#)
        }
    };
    rules[index] = body;
    format!("node-{index}")
}

// JSON string syntax permits escaped codepoints; the independent parser
// rejects invalid surrogate pairs and ambiguous/incomplete documents.
// Integer grammar stays within the explicitly supported 18-digit range.
const BASE: &str = r####"ws ::= [ \t\n\r]*
json-string ::= "\"" ([^"\\\x00-\x1F] | "\\" (["\\/bfnrt] | "u" hex hex hex hex))* "\""
hex ::= [0-9a-fA-F]
json-integer ::= "-"? ("0" | [1-9] [0-9]{0,17})
"####;
