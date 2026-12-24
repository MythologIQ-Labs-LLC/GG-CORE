//! Real-model prefix KV reuse: warm output equals a cold run, a different
//! scope never reuses, and the time to first token is printed. Skips on an
//! LFS pointer unless GG_CORE_REQUIRE_REAL_MODEL=1.
//!
//! Needs the load path to carry `GgufConfig::prefix_cache` into the context
//! shape (`working_memory::shape_for_config`, wired by `integrator.patch`).

use std::time::Instant;

use super::super::test_fixture;
use super::super::GgufConfig;
use super::test_probe::take_reused;
use super::*;

const SCOPE_A: ReuseScope = [0xA5; 32];
const SCOPE_B: ReuseScope = [0x5A; 32];

fn generator(prefix_cache: bool) -> Option<GgufGenerator> {
    let path = test_fixture::real_model()?;
    let cfg = GgufConfig {
        n_ctx: 4096,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts: 1,
        prefix_cache,
        ..Default::default()
    };
    Some(GgufGenerator::load("qwen".into(), path, &cfg).expect("load real fixture"))
}

fn greedy(max: u32) -> InferenceConfig {
    InferenceConfig {
        max_tokens: Some(max),
        temperature: 0.0,
        top_p: 1.0,
        top_k: 1,
        repetition_penalty: 1.0,
        ..InferenceConfig::default()
    }
}

/// A long shared system prompt (well over two 256-token batches).
fn system() -> String {
    "You are a careful assistant. Answer briefly and accurately. ".repeat(60)
}

fn prompt(question: &str) -> String {
    format!("{}\nQuestion: {question}\nAnswer:", system())
}

fn run(g: &GgufGenerator, p: &str, scope: Option<ReuseScope>) -> GenerationResult {
    g.generate_scoped(p, &greedy(24), None, scope)
        .expect("generate")
}

#[test]
fn warm_prefix_output_equals_cold_output() {
    let _serial = test_fixture::serial();
    let (Some(warm), Some(cold)) = (generator(true), generator(false)) else {
        return;
    };
    assert!(
        warm.prefix_cache_enabled(),
        "prefix_cache must reach the shape"
    );
    let second = prompt("What colour is a clear daytime sky?");
    run(&warm, &prompt("Name a large ocean."), Some(SCOPE_A));
    assert_eq!(take_reused(), Some(0), "first request starts cold");
    let warm_out = run(&warm, &second, Some(SCOPE_A));
    let reused = take_reused().expect("scoped prefill ran");
    assert!(reused >= 512, "shared system prompt reused, got {reused}");
    let cold_out = run(&cold, &second, None);
    assert_eq!(warm_out.text, cold_out.text, "warm must equal cold");
    assert_eq!(warm_out.tokens_generated, cold_out.tokens_generated);
    assert_eq!(warm_out.finish_reason, cold_out.finish_reason);
}

#[test]
fn identical_repeat_reuses_all_but_the_final_batch() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(true) else {
        return;
    };
    let p = prompt("Say hello.");
    let first = run(&g, &p, Some(SCOPE_A));
    let again = run(&g, &p, Some(SCOPE_A));
    assert!(take_reused().expect("scoped prefill ran") > 0);
    assert_eq!(first.text, again.text);
}

#[test]
fn a_different_scope_never_reuses_and_still_matches_cold() {
    let _serial = test_fixture::serial();
    let (Some(warm), Some(cold)) = (generator(true), generator(false)) else {
        return;
    };
    let second = prompt("What is two plus two?");
    run(&warm, &prompt("Name a planet."), Some(SCOPE_A));
    let other = run(&warm, &second, Some(SCOPE_B));
    assert_eq!(
        take_reused(),
        Some(0),
        "scope B must not reuse scope A's KV"
    );
    // An unscoped request clears kept KV and never records reuse.
    let unscoped = run(&warm, &second, None);
    assert_eq!(take_reused(), None, "unscoped requests take the plain path");
    let cold_out = run(&cold, &second, None);
    assert_eq!(other.text, cold_out.text);
    assert_eq!(unscoped.text, cold_out.text);
    // Scope A's KV was evicted by scope B and the unscoped clear.
    run(&warm, &second, Some(SCOPE_A));
    assert_eq!(take_reused(), Some(0));
}

#[test]
fn time_to_first_token_cold_vs_warm() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(true) else {
        return;
    };
    let one = greedy(1);
    let p = prompt("Reply with one word.");
    let t = Instant::now();
    g.generate_scoped(&p, &one, None, Some(SCOPE_A))
        .expect("cold");
    let cold = t.elapsed();
    let t = Instant::now();
    g.generate_scoped(&p, &one, None, Some(SCOPE_A))
        .expect("warm");
    let warm = t.elapsed();
    let reused = take_reused().unwrap_or(0);
    eprintln!("prefix-cache TTFT: cold {cold:?}, warm {warm:?}, reused {reused} tokens");
    assert!(reused > 0);
}
