//! `infer` command-line arguments and prompt assembly.
//!
//! Split out of `runtime_init.rs`; behaviour is unchanged except for the
//! `--messages FILE` conversation input (#289), which replaces `--prompt`
//! and `--system` and requires a chat template.

use std::path::PathBuf;

use crate::chat_conversation::{read_turns, render};
use crate::chat_template::{format_prompt, ChatTemplate};

const USAGE: &str = "Usage: GG-CORE infer --model <MODEL> (--prompt <PROMPT> | --messages <FILE>) \
[--max-tokens N] [--temperature T] [--stream | --json] [--timeout-ms MS] [--chat-template ID] [--system TEXT]";

/// Default `infer` request deadline (ms) when `--timeout-ms` is not given.
const DEFAULT_INFER_TIMEOUT_MS: u64 = 300_000;

#[derive(Debug)]
pub(crate) struct InferArgs {
    pub(crate) model_id: String,
    prompt: String,
    messages: Option<PathBuf>,
    pub(crate) max_tokens: usize,
    /// Sampling temperature; `None` keeps the daemon default. 0 is greedy.
    pub(crate) temperature: Option<f32>,
    pub(crate) stream: bool,
    pub(crate) json: bool,
    chat_template: Option<ChatTemplate>,
    system: Option<String>,
    pub(crate) timeout_ms: u64,
}

impl Default for InferArgs {
    fn default() -> Self {
        Self {
            model_id: String::new(),
            prompt: String::new(),
            messages: None,
            max_tokens: 256,
            temperature: None,
            stream: false,
            json: false,
            chat_template: None,
            system: None,
            timeout_ms: DEFAULT_INFER_TIMEOUT_MS,
        }
    }
}

/// Parse `args` (the full argv; flags start at index 2).
pub(crate) fn parse(args: &[String]) -> Result<InferArgs, String> {
    let mut out = InferArgs::default();
    let mut i = 2;
    while i < args.len() {
        let flag = args[i].as_str();
        if matches!(flag, "--stream" | "--json") {
            out.stream |= flag == "--stream";
            out.json |= flag == "--json";
            i += 1;
            continue;
        }
        let value = args.get(i + 1).map(String::as_str);
        out.set(flag, value)?;
        i += 2;
    }
    let has_input = !out.prompt.is_empty() || out.messages.is_some();
    if out.model_id.is_empty() || !has_input {
        return Err(USAGE.into());
    }
    if !out.prompt.is_empty() && out.messages.is_some() {
        return Err("--messages replaces --prompt; give only one".into());
    }
    Ok(out)
}

impl InferArgs {
    fn set(&mut self, flag: &str, value: Option<&str>) -> Result<(), String> {
        let missing = || format!("Missing value for {flag}");
        match flag {
            "--model" => self.model_id = value.ok_or_else(missing)?.into(),
            "--prompt" => self.prompt = value.ok_or_else(missing)?.into(),
            "--messages" => self.messages = Some(value.ok_or_else(missing)?.into()),
            "--max-tokens" => self.max_tokens = value.ok_or_else(missing)?.parse().unwrap_or(256),
            "--temperature" => self.temperature = Some(temperature(value)?),
            "--chat-template" => self.set_template(value)?,
            "--system" => self.set_system(value)?,
            "--timeout-ms" => match value.and_then(|v| v.parse::<u64>().ok()) {
                Some(ms) if ms > 0 => self.timeout_ms = ms,
                _ => return Err("--timeout-ms requires a positive integer".into()),
            },
            _ => return Err(format!("Unknown argument: {flag}")),
        }
        Ok(())
    }

    fn set_template(&mut self, value: Option<&str>) -> Result<(), String> {
        if self.chat_template.is_some() {
            return Err("--chat-template may only be provided once".into());
        }
        let name = value.ok_or("--chat-template requires a model template identifier")?;
        let template = ChatTemplate::parse(name).map_err(|m| format!("--chat-template: {m}"))?;
        self.chat_template = Some(template);
        Ok(())
    }

    fn set_system(&mut self, value: Option<&str>) -> Result<(), String> {
        if self.system.is_some() {
            return Err("--system may only be provided once".into());
        }
        self.system = Some(value.ok_or("--system requires a message")?.into());
        Ok(())
    }

    /// The prompt text to send. Raw completions stay unchanged; chat formats
    /// are explicit opt-in. The daemon still performs all auth, ingress and
    /// egress and resource checks.
    pub(crate) fn prompt(&self) -> Result<String, String> {
        let template = self.chat_template.unwrap_or(ChatTemplate::Raw);
        let Some(path) = &self.messages else {
            return format_prompt(template, &self.prompt, self.system.as_deref())
                .map_err(|m| format!("infer: {m}"));
        };
        if self.system.is_some() {
            return Err("infer: --messages carries its own system turn; drop --system".into());
        }
        let markup = template
            .markup()
            .ok_or("infer: --messages requires --chat-template")?;
        let turns = read_turns(path).map_err(|m| format!("infer: {m}"))?;
        render(&markup, &turns).map_err(|m| format!("infer: {m}"))
    }
}

/// A finite temperature in `0.0..=2.0`.
fn temperature(value: Option<&str>) -> Result<f32, String> {
    match value.and_then(|v| v.parse::<f32>().ok()) {
        Some(t) if (0.0..=2.0).contains(&t) => Ok(t),
        _ => Err("--temperature requires a number from 0 to 2".into()),
    }
}

#[cfg(test)]
#[path = "infer_args_tests.rs"]
mod tests;
