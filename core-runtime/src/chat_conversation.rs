//! Multi-turn chat rendering for `infer --messages` (#289).
//!
//! The client renders the whole conversation each request; the daemon keeps
//! no conversation state. Turns are an optional leading system turn, then
//! user and assistant turns alternating from user, ending with the user
//! turn to answer. Every turn is checked for control-token syntax and
//! emptiness before anything is rendered.

use std::path::Path;

use serde::Deserialize;

use crate::chat_template::{has_reserved, Markup};

/// Largest messages file read, far above any admissible prompt.
const MAX_MESSAGES_BYTES: u64 = 1 << 20;
pub(crate) const EMPTY_TURN: &str = "a chat message must not be empty";
const RESERVED_TURN: &str = "chat input contains reserved model control-token syntax";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Turn {
    pub(crate) role: Role,
    pub(crate) content: String,
}

impl Turn {
    pub(crate) fn system(content: &str) -> Self {
        Self::new(Role::System, content)
    }
    pub(crate) fn user(content: &str) -> Self {
        Self::new(Role::User, content)
    }
    fn new(role: Role, content: &str) -> Self {
        let content = content.to_string();
        Self { role, content }
    }
}

/// Read a JSON array of `{"role", "content"}` turns from `path`.
pub(crate) fn read_turns(path: &Path) -> Result<Vec<Turn>, String> {
    let size = std::fs::metadata(path)
        .map_err(|e| format!("cannot read messages file: {e}"))?
        .len();
    if size > MAX_MESSAGES_BYTES {
        return Err(format!("messages file exceeds {MAX_MESSAGES_BYTES} bytes"));
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read messages file: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("invalid messages file: {e}"))
}

/// Render `turns` with `markup`, ending in the assistant generation prompt.
pub(crate) fn render(markup: &Markup, turns: &[Turn]) -> Result<String, &'static str> {
    check_order(turns)?;
    if turns.iter().any(|t| has_reserved(markup, &t.content)) {
        return Err(RESERVED_TURN);
    }
    if turns.iter().any(|t| t.content.trim().is_empty()) {
        return Err(EMPTY_TURN);
    }
    let mut out = String::from(markup.lead);
    let mut folded_system: Option<&str> = None;
    for turn in turns {
        match turn.role {
            Role::System => folded_system = push_system(&mut out, markup, &turn.content),
            Role::User => push_user(&mut out, markup, folded_system.take(), &turn.content),
            Role::Assistant => {
                out.push_str(markup.history);
                out.push_str(turn.content.trim());
                out.push_str(markup.user.1);
            }
        }
    }
    out.push_str(markup.assistant);
    Ok(out)
}

/// Emit a system turn, or return it to lead the next user turn when the
/// template has no system role.
fn push_system<'a>(out: &mut String, markup: &Markup, content: &'a str) -> Option<&'a str> {
    let Some((open, close)) = markup.system else {
        return Some(content);
    };
    out.push_str(open);
    out.push_str(content);
    out.push_str(close);
    None
}

fn push_user(out: &mut String, markup: &Markup, system: Option<&str>, content: &str) {
    out.push_str(markup.user.0);
    if let Some(system) = system {
        out.push_str(system);
        out.push_str("\n\n");
    }
    out.push_str(content);
    out.push_str(markup.user.1);
}

/// Optional system first, then user/assistant alternating from user, and
/// the last turn is the user turn to answer.
fn check_order(turns: &[Turn]) -> Result<(), &'static str> {
    let body = match turns.first() {
        Some(first) if first.role == Role::System => &turns[1..],
        _ => turns,
    };
    if body.last().map(|t| t.role) != Some(Role::User) {
        return Err("a conversation must end with a user turn");
    }
    let alternating = body.iter().enumerate().all(|(i, turn)| {
        let expected = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        turn.role == expected
    });
    if !alternating {
        return Err("turns must alternate user and assistant after an optional system turn");
    }
    Ok(())
}

#[cfg(test)]
#[path = "chat_conversation_tests.rs"]
mod tests;
