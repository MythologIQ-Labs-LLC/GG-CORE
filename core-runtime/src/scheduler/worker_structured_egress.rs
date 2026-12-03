//! Fail closed on any egress intervention. Scan both serialized JSON and
//! decoded scalar content, so JSON escaping is not a sanitizer bypass.

use crate::engine::inference::{InferenceError, InferenceResult};
use crate::engine::{structured::StructuredContract, FinishReason, GenerationResult};
use crate::security::SecurityPipeline;
use serde_json::Value;

const MAX_VISITED_NODES: usize = 1024;

fn rejected() -> InferenceError {
    InferenceError::SecurityRejected(
        "structured output rejected by security or schema policy".into(),
    )
}

pub(super) fn validate(
    security: &SecurityPipeline,
    model_id: &str,
    contract: &StructuredContract,
    result: GenerationResult,
) -> Result<InferenceResult, InferenceError> {
    if result.finish_reason != FinishReason::Stop {
        return Err(rejected());
    }
    let mut totals = Totals::default();
    let verdict = validate_document(security, contract, &result.text, &mut totals);
    crate::telemetry::record_output_sanitize(model_id, totals.latency, totals.redactions);
    verdict?;
    Ok(InferenceResult {
        output: result.text,
        tokens_generated: result.tokens_generated as usize,
        finished: true,
        prompt_tokens: result.prompt_tokens.map(|n| n as usize),
        finish_reason: Some(result.finish_reason),
    })
}

#[derive(Default)]
struct Totals {
    latency: u64,
    redactions: u64,
    visited: usize,
}

fn unchanged(
    security: &SecurityPipeline,
    text: &str,
    totals: &mut Totals,
) -> Result<(), InferenceError> {
    let result = security.sanitize_output(text);
    totals.latency = totals.latency.saturating_add(result.latency_us);
    totals.redactions = totals.redactions.saturating_add(result.redactions as u64);
    if result.modified
        || result.redactions != 0
        || result.output != text
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(rejected());
    }
    Ok(())
}

fn validate_document(
    security: &SecurityPipeline,
    contract: &StructuredContract,
    text: &str,
    totals: &mut Totals,
) -> Result<(), InferenceError> {
    // Refuse instead of attempting to repair redacted JSON, even if a repair
    // might still match the schema. Never return the raw rejected value.
    if text.len() > crate::engine::structured::MAX_OUTPUT_BYTES {
        return Err(rejected());
    }
    unchanged(security, text, totals)?;
    let value = contract
        .validate_output(text.as_bytes())
        .map_err(|_| rejected())?;
    scan_value(security, &value, totals)
}

fn scan_value(
    security: &SecurityPipeline,
    value: &Value,
    totals: &mut Totals,
) -> Result<(), InferenceError> {
    totals.visited += 1;
    if totals.visited > MAX_VISITED_NODES {
        return Err(rejected());
    }
    match value {
        Value::String(text) => unchanged(security, text, totals),
        Value::Number(number) => unchanged(security, &number.to_string(), totals),
        Value::Array(values) => {
            for value in values {
                scan_value(security, value, totals)?;
            }
            Ok(())
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                unchanged(security, key, totals)?;
                scan_value(security, value, totals)?;
            }
            Ok(())
        }
        Value::Bool(_) | Value::Null => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::SecurityConfig;

    #[test]
    fn clean_document_passes_but_decoded_nul_and_escaped_pii_fail() {
        let schema = br#"{"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}"#;
        let contract = StructuredContract::compile(schema).unwrap();
        let sec = SecurityPipeline::from_config(&SecurityConfig::default());
        for (document, allowed) in [
            (r#"{"text":"hello"}"#, true),
            (r#"{"text":"bad\u0000value"}"#, false),
            (r#"{"text":"someone\u0040example\u002ecom"}"#, false),
            (r#"{"text":"hello","extra":1}"#, false),
        ] {
            assert_eq!(
                validate_document(&sec, &contract, document, &mut Totals::default()).is_ok(),
                allowed
            );
        }
    }
}
