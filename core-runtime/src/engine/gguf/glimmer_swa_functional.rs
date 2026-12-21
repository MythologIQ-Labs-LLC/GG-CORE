//! #335 development-only functional probe on the pinned Glimmer model (CPU).
//! Production paths: `tokenize`, `create_context`, prefill, `decode_loop`,
//! `generation_result` and `stream_in` with the egress sanitizer. Prints
//! structure only (marker IDs, recipients, counts, digests) and the user
//! answer; full transcripts go to GG335_PRIVATE_DIR, never to evidence.
use super::LlamaBackendInner;
use crate::engine::gguf::GgufConfig;
use crate::engine::{FinishReason, InferenceConfig, StreamBound, StreamItem, TokenStream};
use crate::security::stream_sanitizer::StreamSanitizer;
use crate::security::{SecurityConfig, SecurityPipeline};
use llama_cpp_2::token::LlamaToken;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};

const BOS: i32 = 200000;
const EOM: i32 = 200007;
const START: &str = "<|start|>assistant";
const TURN2: &str = "<|eot|><|start|>user<|message|>What is my name and my favourite number?<|eot|><|start|>assistant";

struct Turn {
    ids: Vec<LlamaToken>,
    reason: FinishReason,
    visible: String,
    special: String,
}

fn greedy(max_tokens: u32) -> InferenceConfig {
    InferenceConfig {
        max_tokens: Some(max_tokens),
        temperature: 0.0,
        top_p: 1.0,
        top_k: 1,
        ..InferenceConfig::default()
    }
}

fn special_text(b: &LlamaBackendInner, ids: &[LlamaToken]) -> String {
    let vocab = b.model.vocab();
    let mut bytes = Vec::new();
    for &t in ids {
        bytes.extend_from_slice(&vocab.token_to_piece(t, true, None));
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn digest(ids: &[LlamaToken]) -> String {
    let mut h = Sha256::new();
    for t in ids {
        h.update(t.0.to_le_bytes());
    }
    hex::encode(&h.finalize()[..8])
}

/// Items 1 and 2: BOS reaching inference and native EOG classification.
fn tokens(b: &LlamaBackendInner, rendered: &str) {
    let vocab = b.model.vocab();
    for id in [200000, 200001, 200007, 200008] {
        let t = LlamaToken(id);
        eprintln!(
            "GG335F class id={id} control={} eog={}",
            vocab.is_control(t),
            vocab.is_eog(t)
        );
    }
    let raw = vocab.tokenize(rendered.as_bytes(), true, true);
    let prod = b.tokenize(rendered).unwrap();
    let ids: Vec<String> = prod.iter().map(|t| t.0.to_string()).collect();
    private("prompt_ids.txt", &ids.join(","));
    let count = |v: &[LlamaToken]| v.iter().filter(|t| t.0 == BOS).count();
    eprintln!(
        "GG335F bos native_add_special={} ggcore_tokenize={} prompt_tokens={}",
        count(&raw),
        count(&prod),
        prod.len()
    );
}

/// Unary turn on a fresh production context.
fn unary(
    b: &LlamaBackendInner,
    prompt: &str,
    max: u32,
    stop: super::super::prefill::StopCheck<'_>,
) -> Turn {
    let mut ctx = b.create_context().unwrap();
    let tokens = b.tokenize(prompt).unwrap();
    if !b.prefill(&mut ctx, &tokens, stop).unwrap() {
        let (ids, visible, special) = (Vec::new(), String::new(), String::new());
        return Turn {
            ids,
            reason: FinishReason::Cancelled,
            visible,
            special,
        };
    }
    let (ids, reason) = b
        .decode_loop(&mut ctx, &tokens, max, &greedy(max), stop, None)
        .unwrap();
    let visible = b
        .generation_result(&ids, reason.clone(), tokens.len())
        .unwrap()
        .text;
    let special = special_text(b, &ids);
    Turn {
        ids,
        reason,
        visible,
        special,
    }
}

/// Item 6: the streaming path with the default egress sanitizer.
fn streamed(b: &LlamaBackendInner, prompt: &str, max: u32) -> String {
    let pipeline = SecurityPipeline::from_config(&SecurityConfig::default());
    let mut san = StreamSanitizer::new(&pipeline);
    let (tx, mut rx) = TokenStream::new(4096, StreamBound::default());
    let mut ctx = b.create_context().unwrap();
    b.stream_in(&mut ctx, prompt, &greedy(max), &tx, None, Some(&mut san))
        .unwrap();
    drop(tx);
    let mut text = String::new();
    while let Some(item) = tokio_test::block_on(rx.next()) {
        if let StreamItem::Text(chunk) = item {
            text.push_str(&chunk);
        }
    }
    text
}

/// Items 3-5: recipients, EOM closure and visible/special agreement.
fn structure(label: &str, t: &Turn) -> String {
    let segments: Vec<&str> = t.special.split(START).collect();
    let mut recipients = Vec::new();
    let mut closed = true;
    for (i, seg) in segments.iter().enumerate() {
        let to = seg.split("<|message|>").next().unwrap_or("").trim();
        recipients.push(to.trim_start_matches("to=").to_string());
        let last = i + 1 == segments.len();
        closed &= last || seg.ends_with("<|eom|>");
    }
    let user = segments
        .last()
        .and_then(|s| s.split_once("to=user<|message|>"));
    let answer = user.map(|(_, a)| a.to_string()).unwrap_or_default();
    eprintln!(
        "GG335F turn case={label} generated={} reason={:?} ids_sha={} eom_ids={} recipients={recipients:?} \
         nonfinal_closed_by_eom={closed} final_is_user={} visible_equals_special={} user_answer={answer:?}",
        t.ids.len(),
        t.reason,
        digest(&t.ids),
        t.ids.iter().filter(|x| x.0 == EOM).count(),
        user.is_some(),
        t.visible == t.special
    );
    answer
}

fn private(name: &str, text: &str) {
    if let Some(dir) = std::env::var_os("GG335_PRIVATE_DIR") {
        std::fs::write(std::path::Path::new(&dir).join(name), text).unwrap();
    }
}

fn cancel_then_recover(b: &LlamaBackendInner, prompt: &str, baseline: &[LlamaToken]) {
    let checks = AtomicUsize::new(0);
    let stop = || checks.fetch_add(1, Ordering::SeqCst) >= 12;
    let cancelled = unary(b, prompt, 64, Some(&stop));
    eprintln!(
        "GG335F cancel reason={:?} generated={}",
        cancelled.reason,
        cancelled.ids.len()
    );
    assert_eq!(cancelled.reason, FinishReason::Cancelled);
    let n = baseline.len().min(24);
    let again = unary(b, prompt, u32::try_from(n).unwrap(), None);
    eprintln!(
        "GG335F recovery matched_prefix={} of {n}",
        again.ids[..] == baseline[..n]
    );
    assert_eq!(&again.ids[..], &baseline[..n]);
}

#[test]
#[ignore = "development probe: requires pinned Glimmer model on an isolated CPU host"]
fn glimmer_swa_functional() {
    let path = std::env::var_os("GG_CORE_GLIMMER_MODEL").expect("set GG_CORE_GLIMMER_MODEL");
    let file = std::env::var_os("GG335_PROMPT_FILE").expect("set GG335_PROMPT_FILE");
    // Verbatim official-template output, including its own BOS (item 1).
    let rendered = std::fs::read_to_string(file).unwrap();
    let config = GgufConfig {
        n_ctx: 8192,
        n_gpu_layers: 0,
        n_threads: 4,
        n_contexts: 1,
        ..Default::default()
    };
    let b = LlamaBackendInner::load(std::path::Path::new(&path), &config).unwrap();
    eprintln!(
        "GG335F reduced_build={}",
        super::glimmer_swa::requested().unwrap()
    );
    tokens(&b, &rendered);
    let first = unary(&b, &rendered, 192, None);
    structure("turn1_unary", &first);
    let stream_text = streamed(&b, &rendered, 192);
    eprintln!(
        "GG335F stream equals_unary_visible={} chars={}",
        stream_text == first.visible,
        stream_text.len()
    );
    let history = format!("{rendered}{}{TURN2}", first.special);
    private("turn1_special.txt", &first.special);
    private("history_turn2.txt", &history);
    let second = unary(&b, &history, 192, None);
    let answer = structure("turn2_unary", &second);
    eprintln!(
        "GG335F continuity name={} number={}",
        answer.contains("Orla"),
        answer.contains("17")
    );
    cancel_then_recover(&b, &rendered, &first.ids);
}
