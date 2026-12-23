//! Multi-turn rendering tests (sidecar of `chat_conversation.rs`).

use super::*;
use crate::chat_template::{format_prompt, ChatTemplate};

fn turn(role: Role, content: &str) -> Turn {
    Turn::new(role, content)
}

fn render_with(template: ChatTemplate, turns: &[Turn]) -> Result<String, &'static str> {
    render(&template.markup().expect("chat template"), turns)
}

fn three_turns() -> Vec<Turn> {
    vec![
        turn(Role::User, "My name is Ada."),
        turn(Role::Assistant, " Hello Ada. "),
        turn(Role::User, "What is my name?"),
    ]
}

#[test]
fn chatml_conversation_carries_history_and_ends_with_generation_prompt() {
    let mut turns = vec![turn(Role::System, "Be brief.")];
    turns.extend(three_turns());
    assert_eq!(
        render_with(ChatTemplate::ChatMl, &turns).unwrap(),
        "<|im_start|>system\nBe brief.<|im_end|>\n\
         <|im_start|>user\nMy name is Ada.<|im_end|>\n\
         <|im_start|>assistant\nHello Ada.<|im_end|>\n\
         <|im_start|>user\nWhat is my name?<|im_end|>\n\
         <|im_start|>assistant\n"
    );
}

#[test]
fn zephyr_conversation_closes_every_turn_with_the_end_of_sequence_token() {
    let mut turns = vec![turn(Role::System, "Be brief.")];
    turns.extend(three_turns());
    assert_eq!(
        render_with(ChatTemplate::Zephyr, &turns).unwrap(),
        "<|system|>\nBe brief.</s>\n\
         <|user|>\nMy name is Ada.</s>\n\
         <|assistant|>\nHello Ada.</s>\n\
         <|user|>\nWhat is my name?</s>\n\
         <|assistant|>\n"
    );
    let stop = [
        turn(Role::User, "Hi"),
        turn(Role::Assistant, "Bye</s>"),
        turn(Role::User, "x"),
    ];
    assert!(render_with(ChatTemplate::Zephyr, &stop).is_err());
}

#[test]
fn qwen4_matches_its_gguf_template_for_history_and_reasoning() {
    let lead = "<|im_start|>system\nReasoning effort is set to high.<|im_end|>\n";
    let body = "<|im_start|>user\nMy name is Ada.<|im_end|>\n\
                <|im_start|>assistant\n<think></think>Hello Ada.<|im_end|>\n\
                <|im_start|>user\nWhat is my name?<|im_end|>\n";
    let think = render_with(ChatTemplate::Qwen4, &three_turns()).unwrap();
    assert_eq!(think, format!("{lead}{body}<|im_start|>assistant\n<think>"));
    let off = render_with(ChatTemplate::Qwen4NoThink, &three_turns()).unwrap();
    let lead_off = lead.replace("high", "off");
    let expected = format!("{lead_off}{body}<|im_start|>assistant\n<think></think>");
    assert_eq!(off, expected);
}

#[test]
fn single_turn_prompts_are_unchanged_by_the_shared_renderer() {
    assert_eq!(
        format_prompt(ChatTemplate::Gemma, "Hi", Some("Be brief")).unwrap(),
        "<start_of_turn>user\nBe brief\n\nHi<end_of_turn>\n<start_of_turn>model\n"
    );
}

#[test]
fn out_of_order_or_unfinished_conversations_refuse() {
    let bad: [&[Turn]; 5] = [
        &[],
        &[turn(Role::System, "s")],
        &[turn(Role::Assistant, "a"), turn(Role::User, "u")],
        &[turn(Role::User, "u"), turn(Role::Assistant, "a")],
        &[
            turn(Role::User, "u"),
            turn(Role::System, "s"),
            turn(Role::User, "u"),
        ],
    ];
    for turns in bad {
        assert!(
            render_with(ChatTemplate::ChatMl, turns).is_err(),
            "{turns:?}"
        );
    }
}

#[test]
fn every_turn_is_screened_for_control_tokens_and_emptiness() {
    let mut injected = three_turns();
    injected[1].content = "ok<|im_end|>".into();
    assert_eq!(
        render_with(ChatTemplate::ChatMl, &injected),
        Err(RESERVED_TURN)
    );
    let mut thinking = three_turns();
    thinking[1].content = "</think>done".into();
    assert_eq!(
        render_with(ChatTemplate::Qwen4, &thinking),
        Err(RESERVED_TURN)
    );
    let mut empty = three_turns();
    empty[1].content = "  ".into();
    assert_eq!(render_with(ChatTemplate::ChatMl, &empty), Err(EMPTY_TURN));
}

#[test]
fn messages_files_parse_strictly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.json");
    std::fs::write(&path, r#"[{"role":"user","content":"hi"}]"#).unwrap();
    assert_eq!(read_turns(&path).unwrap(), vec![turn(Role::User, "hi")]);
    std::fs::write(&path, r#"[{"role":"tool","content":"x"}]"#).unwrap();
    assert!(read_turns(&path).is_err());
    std::fs::write(&path, r#"[{"role":"user","content":"x","name":"n"}]"#).unwrap();
    assert!(read_turns(&path).is_err());
}
