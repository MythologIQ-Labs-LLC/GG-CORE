//! Explicit, offline prompt formatting for the standalone inference CLI.
//!
//! V1.0.0: opt-in single-turn chat formats for the instruct model families
//! GG-CORE targets. This is NOT model-template auto-detection: the operator
//! names the template that matches the model actually loaded. The default
//! mode remains raw text for legacy and non-chat GGUF models.
//!
//! The daemon tokenizes with `add_special` and `parse_special` enabled, so
//! the model's own BOS is added from GGUF metadata (never written here) and
//! the role delimiters below become real control tokens. For the same
//! reason every chat template rejects control-token syntax in untrusted
//! user or system content.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTemplate {
    Raw,
    /// Qwen2.5 Instruct (ChatML).
    Qwen25,
    /// Generic ChatML (for example SmolLM2 Instruct).
    ChatMl,
    /// Phi-3 / Phi-3.5 Instruct.
    Phi3,
    /// Llama 3.x Instruct (header/eot form; BOS comes from the tokenizer).
    Llama3,
    /// Gemma 2/3 Instruct (no system role: system text leads the user turn).
    Gemma,
}

/// Control-token syntax refused inside chat content for every template.
const RESERVED: [&str; 5] = ["<|", "<start_of_turn>", "<end_of_turn>", "<bos>", "<eos>"];

/// Literal markup around one turn: `(system prefix, system suffix)`,
/// `(user prefix, user suffix)` and the assistant generation prompt.
struct Markup {
    system: Option<(&'static str, &'static str)>,
    user: (&'static str, &'static str),
    assistant: &'static str,
}

impl ChatTemplate {
    pub fn parse(name: &str) -> Result<Self, &'static str> {
        match name {
            "qwen2.5" => Ok(Self::Qwen25),
            "chatml" => Ok(Self::ChatMl),
            "phi3" => Ok(Self::Phi3),
            "llama3" => Ok(Self::Llama3),
            "gemma" => Ok(Self::Gemma),
            _ => Err("unsupported chat template; supported values: \
                      qwen2.5, chatml, phi3, llama3, gemma"),
        }
    }

    fn markup(self) -> Option<Markup> {
        const CHATML: Markup = Markup {
            system: Some(("<|im_start|>system\n", "<|im_end|>\n")),
            user: ("<|im_start|>user\n", "<|im_end|>\n"),
            assistant: "<|im_start|>assistant\n",
        };
        match self {
            Self::Raw => None,
            Self::Qwen25 | Self::ChatMl => Some(CHATML),
            Self::Phi3 => Some(Markup {
                system: Some(("<|system|>\n", "<|end|>\n")),
                user: ("<|user|>\n", "<|end|>\n"),
                assistant: "<|assistant|>\n",
            }),
            Self::Llama3 => Some(Markup {
                system: Some((
                    "<|start_header_id|>system<|end_header_id|>\n\n",
                    "<|eot_id|>",
                )),
                user: ("<|start_header_id|>user<|end_header_id|>\n\n", "<|eot_id|>"),
                assistant: "<|start_header_id|>assistant<|end_header_id|>\n\n",
            }),
            Self::Gemma => Some(Markup {
                system: None,
                user: ("<start_of_turn>user\n", "<end_of_turn>\n"),
                assistant: "<start_of_turn>model\n",
            }),
        }
    }
}

fn has_reserved(content: &str) -> bool {
    RESERVED.iter().any(|token| content.contains(token))
}

/// Prepare one user turn and optional system instructions for a supported
/// instruct model. The operator must select the template for the actual model.
/// There is intentionally no heuristic model-name detection or remote fetch.
pub fn format_prompt(
    template: ChatTemplate,
    user_prompt: &str,
    system: Option<&str>,
) -> Result<String, &'static str> {
    if user_prompt.trim().is_empty() {
        return Err("prompt must not be empty");
    }
    let Some(markup) = template.markup() else {
        if system.is_some() {
            return Err("--system requires --chat-template");
        }
        return Ok(user_prompt.to_string());
    };
    if has_reserved(user_prompt) || system.is_some_and(has_reserved) {
        return Err("chat input contains reserved model control-token syntax");
    }
    if system.is_some_and(|content| content.trim().is_empty()) {
        return Err("--system must not be empty");
    }
    let mut out = String::with_capacity(user_prompt.len() + system.map_or(0, str::len) + 160);
    let mut user = user_prompt.to_string();
    match (system, markup.system) {
        (Some(content), Some((open, close))) => {
            out.push_str(open);
            out.push_str(content);
            out.push_str(close);
        }
        (Some(content), None) => user = format!("{content}\n\n{user_prompt}"),
        (None, _) => {}
    }
    out.push_str(markup.user.0);
    out.push_str(&user);
    out.push_str(markup.user.1);
    out.push_str(markup.assistant);
    Ok(out)
}

#[cfg(test)]
#[path = "chat_template_tests.rs"]
mod tests;
