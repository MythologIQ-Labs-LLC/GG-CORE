//! Strict CLI argument parsing; no prompt content in argument diagnostics.
use crate::ipc::protocol_structured::{
    StructuredParameters, MAX_STRUCTURED_TIMEOUT_MS, MAX_STRUCTURED_TOKENS,
};
use std::collections::BTreeSet;
use std::path::PathBuf;

pub(super) enum Prompt {
    File(PathBuf),
    Stdin,
}

pub(super) enum Schema {
    Document(PathBuf),
    Toolset(PathBuf),
}

pub(super) struct Args {
    pub(super) model: String,
    pub(super) schema: Schema,
    pub(super) prompt: Prompt,
    pub(super) parameters: StructuredParameters,
}

pub(super) fn parse(input: &[String]) -> Result<Args, &'static str> {
    let mut seen = BTreeSet::new();
    let (mut model, mut schema, mut prompt) = (None, None, None);
    let mut parameters = StructuredParameters {
        max_tokens: 256,
        temperature: 0.7,
        top_p: 0.9,
        top_k: 40,
        timeout_ms: 120_000,
    };
    let mut iter = input.iter();
    while let Some(flag) = iter.next() {
        if !seen.insert(flag.as_str()) {
            return Err("repeated argument");
        }
        if flag == "--stdin" {
            if prompt.is_some() {
                return Err("choose exactly one prompt input");
            }
            prompt = Some(Prompt::Stdin);
            continue;
        }
        let value = iter
            .next()
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or("missing argument value")?;
        match flag.as_str() {
            "--model" => model = Some(value.clone()),
            "--schema" if schema.is_none() => schema = Some(Schema::Document(PathBuf::from(value))),
            "--toolset" if schema.is_none() => schema = Some(Schema::Toolset(PathBuf::from(value))),
            "--schema" | "--toolset" => return Err("choose exactly one schema or toolset"),
            "--prompt-file" if prompt.is_none() => {
                prompt = Some(Prompt::File(PathBuf::from(value)))
            }
            "--prompt-file" => return Err("choose exactly one prompt input"),
            "--max-tokens" => parameters.max_tokens = decimal(value)?,
            "--timeout-ms" => parameters.timeout_ms = decimal(value)?,
            "--top-k" => parameters.top_k = decimal(value)?,
            "--temperature" => {
                parameters.temperature = value.parse().map_err(|_| "invalid temperature")?
            }
            "--top-p" => parameters.top_p = value.parse().map_err(|_| "invalid top_p")?,
            _ => return Err("unsupported argument"),
        }
    }
    if !(1..=MAX_STRUCTURED_TIMEOUT_MS).contains(&parameters.timeout_ms)
        || !(1..=MAX_STRUCTURED_TOKENS).contains(&parameters.max_tokens)
        || parameters.top_k > i32::MAX as usize
        || !parameters.temperature.is_finite()
        || !(0.0..=2.0).contains(&parameters.temperature)
        || !parameters.top_p.is_finite()
        || !(0.0 < parameters.top_p && parameters.top_p <= 1.0)
    {
        return Err("invalid structured generation parameters");
    }
    let model = model.ok_or("--model is required")?;
    if model.len() > 256 || model.chars().any(char::is_control) {
        return Err("invalid model ID");
    }
    Ok(Args {
        model,
        schema: schema.ok_or("--schema or --toolset is required")?,
        prompt: prompt.ok_or("--prompt-file or --stdin is required")?,
        parameters,
    })
}

fn decimal<T: std::str::FromStr>(value: &str) -> Result<T, &'static str> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected unsigned decimal");
    }
    value.parse().map_err(|_| "integer exceeds supported range")
}
