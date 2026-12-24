//! Native GPU flash attention through llama.cpp (review of #318).
//!
//! GG-CORE's flash attention is llama.cpp's `GGML_OP_FLASH_ATTN_EXT` kernel,
//! selected by `GgufConfig::flash_attn`. This test generates greedily with
//! every layer offloaded under `auto`, `on` and `off` and prints token counts
//! and output digests as `CUDAQUAL` lines. It asserts behavior only (each
//! policy loads and generates); whether `on`/`auto` output equals `off` is
//! reported, not asserted, until a tolerance is approved.
//!
//! Built only with `gguf-cuda`; returns early unless `GG_CORE_NATIVE_CUDA=1`.
//! Needs the hash-pinned Qwen2.5-0.5B fixture. Run with `--test-threads=1`.

#![cfg(feature = "gguf-cuda")]

#[path = "gguf_cuda_qual/common.rs"]
mod common;

use common::{greedy, load_with_flash, ALL_LAYERS};
use gg_core::engine::gguf::{FlashAttentionPolicy, GgufGenerator};
use gg_core::engine::{InferenceInput, InferenceOutput, Model};
use sha2::{Digest, Sha256};

const PROMPT: &str = "Count from one to ten in words.";
const POLICIES: [FlashAttentionPolicy; 3] = [
    FlashAttentionPolicy::Auto,
    FlashAttentionPolicy::Enabled,
    FlashAttentionPolicy::Disabled,
];

fn report(key: &str, value: impl std::fmt::Display) {
    println!("CUDAQUAL {key}={value}");
}

fn generate(model: &GgufGenerator) -> (String, u32) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let input = InferenceInput::Text(PROMPT.into());
    match rt
        .block_on(model.infer(&input, &greedy(64)))
        .expect("infer")
    {
        InferenceOutput::Generation(g) => (g.text, g.tokens_generated),
        other => panic!("unexpected output {other:?}"),
    }
}

#[test]
fn flash_attention_policies_generate_on_gpu() {
    if std::env::var("GG_CORE_NATIVE_CUDA").ok().as_deref() != Some("1") {
        eprintln!("skipped: set GG_CORE_NATIVE_CUDA=1 on a CUDA host");
        return;
    }
    let mut digests = Vec::new();
    for policy in POLICIES {
        let model = load_with_flash(ALL_LAYERS, 1024, policy).expect("GPU load");
        let (text, tokens) = generate(&model);
        let digest = hex::encode(Sha256::digest(text.as_bytes()));
        report(&format!("fa.{policy}.tokens"), tokens);
        report(&format!("fa.{policy}.digest"), &digest);
        assert!(tokens > 0 && !text.trim().is_empty(), "{policy}: no output");
        digests.push(digest);
    }
    report("fa.on_matches_off", digests[1] == digests[2]);
    report("fa.auto_matches_off", digests[0] == digests[2]);
    report("fa.release_qualification", "NOT_QUALIFIED (evidence only)");
}
