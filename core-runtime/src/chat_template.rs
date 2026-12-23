//! Explicit, offline prompt formatting for the standalone inference CLI.
//!
//! V1.0.0: opt-in chat formats for the instruct model families GG-CORE
//! targets. This is NOT model-template auto-detection: the operator names
//! the template that matches the model actually loaded. The default mode
//! remains raw text for legacy and non-chat GGUF models. Conversations
//! (several turns) are rendered by `chat_conversation.rs` with the same
//! markup.
//!
//! The daemon tokenizes with `add_special` and `parse_special` enabled, so
//! the model's own BOS is added from GGUF metadata (never written here) and
//! the role delimiters below become real control tokens. For the same
//! reason every chat template rejects control-token syntax in untrusted
//! user or system content.

use crate::chat_conversation::{render, Turn, EMPTY_TURN};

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
    /// Qwen4 with reasoning (effort "high"): the reply is the model's
    /// reasoning, a visible `</think>`, then the answer.
    Qwen4,
    /// Qwen4 with reasoning off (effort "off"): the reply is the answer.
    Qwen4NoThink,
    /// Zephyr-style chat whose turns end with the `</s>` end-of-sequence
    /// token (for example TinyLlama 1.1B Chat and Zephyr 7B).
    Zephyr,
}

/// Control-token syntax refused inside chat content for every template.
const RESERVED: [&str; 5] = ["<|", "<start_of_turn>", "<end_of_turn>", "<bos>", "<eos>"];
/// Qwen4's reasoning delimiters are control tokens too.
const THINK: [&str; 2] = ["<think>", "</think>"];

/// Literal markup of one template. `lead` opens every prompt; `history`
/// opens an earlier assistant turn and `assistant` the turn to generate.
/// Every turn closes with the user suffix.
pub(crate) struct Markup {
    pub(crate) lead: &'static str,
    pub(crate) system: Option<(&'static str, &'static str)>,
    pub(crate) user: (&'static str, &'static str),
    pub(crate) history: &'static str,
    pub(crate) assistant: &'static str,
    pub(crate) reserved: &'static [&'static str],
}

const CHATML_USER: (&str, &str) = ("<|im_start|>user\n", "<|im_end|>\n");
const CHATML_SYSTEM: (&str, &str) = ("<|im_start|>system\n", "<|im_end|>\n");
const CHATML: Markup = Markup {
    lead: "",
    system: Some(CHATML_SYSTEM),
    user: CHATML_USER,
    history: "<|im_start|>assistant\n",
    assistant: "<|im_start|>assistant\n",
    reserved: &[],
};
/// Zephyr closes every turn with the end-of-sequence token, so `</s>`,
/// `<s>` and `<unk>` in content would become real control tokens.
const ZEPHYR: Markup = Markup {
    lead: "",
    system: Some(("<|system|>\n", "</s>\n")),
    user: ("<|user|>\n", "</s>\n"),
    history: "<|assistant|>\n",
    assistant: "<|assistant|>\n",
    reserved: &["</s>", "<s>", "<unk>"],
};
/// Qwen4's own template always opens with the reasoning-effort system
/// block and renders earlier assistant turns with an empty think span.
const fn qwen4(lead: &'static str, assistant: &'static str) -> Markup {
    Markup {
        lead,
        system: Some(CHATML_SYSTEM),
        user: CHATML_USER,
        history: "<|im_start|>assistant\n<think></think>",
        assistant,
        reserved: &THINK,
    }
}

impl ChatTemplate {
    pub fn parse(name: &str) -> Result<Self, &'static str> {
        match name {
            "qwen2.5" => Ok(Self::Qwen25),
            "chatml" => Ok(Self::ChatMl),
            "phi3" => Ok(Self::Phi3),
            "llama3" => Ok(Self::Llama3),
            "gemma" => Ok(Self::Gemma),
            "qwen4" => Ok(Self::Qwen4),
            "qwen4-nothink" => Ok(Self::Qwen4NoThink),
            "zephyr" => Ok(Self::Zephyr),
            _ => Err("unsupported chat template; supported values: \
                      qwen2.5, chatml, phi3, llama3, gemma, qwen4, qwen4-nothink, zephyr"),
        }
    }

    pub(crate) fn markup(self) -> Option<Markup> {
        match self {
            Self::Raw => None,
            Self::Qwen25 | Self::ChatMl => Some(CHATML),
            Self::Phi3 => Some(Markup {
                lead: "",
                system: Some(("<|system|>\n", "<|end|>\n")),
                user: ("<|user|>\n", "<|end|>\n"),
                history: "<|assistant|>\n",
                assistant: "<|assistant|>\n",
                reserved: &[],
            }),
            Self::Llama3 => Some(llama3()),
            Self::Zephyr => Some(ZEPHYR),
            Self::Gemma => Some(Markup {
                lead: "",
                system: None,
                user: ("<start_of_turn>user\n", "<end_of_turn>\n"),
                history: "<start_of_turn>model\n",
                assistant: "<start_of_turn>model\n",
                reserved: &[],
            }),
            Self::Qwen4 => Some(qwen4(
                "<|im_start|>system\nReasoning effort is set to high.<|im_end|>\n",
                "<|im_start|>assistant\n<think>",
            )),
            Self::Qwen4NoThink => Some(qwen4(
                "<|im_start|>system\nReasoning effort is set to off.<|im_end|>\n",
                "<|im_start|>assistant\n<think></think>",
            )),
        }
    }
}

fn llama3() -> Markup {
    const ASSISTANT: &str = "<|start_header_id|>assistant<|end_header_id|>\n\n";
    Markup {
        lead: "",
        system: Some((
            "<|start_header_id|>system<|end_header_id|>\n\n",
            "<|eot_id|>",
        )),
        user: ("<|start_header_id|>user<|end_header_id|>\n\n", "<|eot_id|>"),
        history: ASSISTANT,
        assistant: ASSISTANT,
        reserved: &[],
    }
}

/// Whether `content` holds control-token syntax for this markup.
pub(crate) fn has_reserved(markup: &Markup, content: &str) -> bool {
    let reserved = RESERVED.iter().chain(markup.reserved);
    reserved.into_iter().any(|token| content.contains(token))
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
    let mut turns: Vec<Turn> = system.map(Turn::system).into_iter().collect();
    turns.push(Turn::user(user_prompt));
    match render(&markup, &turns) {
        Err(EMPTY_TURN) => Err("--system must not be empty"),
        rendered => rendered,
    }
}

#[cfg(test)]
#[path = "chat_template_tests.rs"]
mod tests;
