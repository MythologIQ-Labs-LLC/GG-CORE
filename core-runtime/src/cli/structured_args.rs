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

/// Parse `--flag value` pairs (`--stdin` takes no value). Every flag may
/// appear once; prompt and schema sources are mutually exclusive.
pub(super) fn parse(input: &[String]) -> Result<Args, &'static str> {
    let mut seen = BTreeSet::new();
    let mut builder = Builder::new();
    let mut iter = input.iter();
    while let Some(flag) = iter.next() {
        if !seen.insert(flag.as_str()) {
            return Err("repeated argument");
        }
        if flag == "--stdin" {
            builder.set_prompt(Prompt::Stdin)?;
            continue;
        }
        let value = iter
            .next()
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or("missing argument value")?;
        builder.apply(flag, value)?;
    }
    builder.finish()
}

struct Builder {
    model: Option<String>,
    schema: Option<Schema>,
    prompt: Option<Prompt>,
    parameters: StructuredParameters,
}

impl Builder {
    fn new() -> Self {
        Self {
            model: None,
            schema: None,
            prompt: None,
            parameters: StructuredParameters {
                max_tokens: 256,
                temperature: 0.7,
                top_p: 0.9,
                top_k: 40,
                timeout_ms: 120_000,
            },
        }
    }

    fn set_prompt(&mut self, prompt: Prompt) -> Result<(), &'static str> {
        if self.prompt.is_some() {
            return Err("choose exactly one prompt input");
        }
        self.prompt = Some(prompt);
        Ok(())
    }

    fn set_schema(&mut self, schema: Schema) -> Result<(), &'static str> {
        if self.schema.is_some() {
            return Err("choose exactly one schema or toolset");
        }
        self.schema = Some(schema);
        Ok(())
    }

    fn apply(&mut self, flag: &str, value: &str) -> Result<(), &'static str> {
        match flag {
            "--model" => self.model = Some(value.to_owned()),
            "--schema" => self.set_schema(Schema::Document(PathBuf::from(value)))?,
            "--toolset" => self.set_schema(Schema::Toolset(PathBuf::from(value)))?,
            "--prompt-file" => self.set_prompt(Prompt::File(PathBuf::from(value)))?,
            "--max-tokens" => self.parameters.max_tokens = decimal(value)?,
            "--timeout-ms" => self.parameters.timeout_ms = decimal(value)?,
            "--top-k" => self.parameters.top_k = decimal(value)?,
            "--temperature" => {
                self.parameters.temperature = value.parse().map_err(|_| "invalid temperature")?
            }
            "--top-p" => self.parameters.top_p = value.parse().map_err(|_| "invalid top_p")?,
            _ => return Err("unsupported argument"),
        }
        Ok(())
    }

    fn finish(self) -> Result<Args, &'static str> {
        validate_parameters(&self.parameters)?;
        let model = self.model.ok_or("--model is required")?;
        if model.len() > 256 || model.chars().any(char::is_control) {
            return Err("invalid model ID");
        }
        Ok(Args {
            model,
            schema: self.schema.ok_or("--schema or --toolset is required")?,
            prompt: self.prompt.ok_or("--prompt-file or --stdin is required")?,
            parameters: self.parameters,
        })
    }
}

fn validate_parameters(parameters: &StructuredParameters) -> Result<(), &'static str> {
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
    Ok(())
}

fn decimal<T: std::str::FromStr>(value: &str) -> Result<T, &'static str> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected unsigned decimal");
    }
    value.parse().map_err(|_| "integer exceeds supported range")
}
