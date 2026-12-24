//! Real-model regressions for prepared, reused contexts (plan v4 tests
//! 1-6, 8). Skip on an LFS pointer unless GG_CORE_REQUIRE_REAL_MODEL=1.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::backend::contexts_created_here;
use super::super::context_pool::PoolError;
use super::super::prepared_context::test_hooks::fail_next_resets;
use super::super::test_fixture;
use super::super::GgufConfig;
use super::*;
use crate::engine::{InferenceConfig, Model};

fn generator(n_contexts: u32) -> Option<GgufGenerator> {
    let path = test_fixture::real_model()?;
    let cfg = GgufConfig {
        n_ctx: 2048,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts,
        ..Default::default()
    };
    Some(GgufGenerator::load("qwen".into(), path, &cfg).expect("load real fixture"))
}

fn cfg(max: u32, temperature: f32, top_p: f32, repetition_penalty: f32) -> InferenceConfig {
    InferenceConfig {
        max_tokens: Some(max),
        temperature,
        top_p,
        repetition_penalty,
        ..InferenceConfig::default()
    }
}

fn greedy(max: u32) -> InferenceConfig {
    InferenceConfig {
        top_k: 1,
        ..cfg(max, 0.0, 1.0, 1.0)
    }
}

fn text(g: &GgufGenerator, prompt: &str, c: &InferenceConfig) -> String {
    g.run_unary(prompt, c, None).expect("generate").text
}

fn wait_live(g: &GgufGenerator, live: usize) {
    let start = Instant::now();
    while g.prepared_status().map(|s| s.live) != Some(live) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{:?}",
            g.prepared_status()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

const LONG: &str = "The brown fox walks beside a clear river under a quiet blue sky. ";
const SECRET: &str = "Tenant A confidential: the vault code is ZEBRA-4471-QUARTZ-9902 and the launch window is Tuesday at dawn. ";

#[test]
fn no_request_path_creates_a_context() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(1) else { return };
    let before = contexts_created_here();
    text(&g, "Answer in one word: hello.", &greedy(4));
    let (tx, _rx) = crate::engine::TokenStream::new(64, crate::engine::StreamBound::default());
    g.run_stream("Count to three.", &greedy(4), &tx, None, None)
        .expect("stream");
    let always = || true;
    let r = g
        .run_unary("stopped at entry", &greedy(4), Some(&always))
        .expect("stopped");
    assert_eq!(r.finish_reason, FinishReason::Cancelled);
    let overlong = g.run_unary(&LONG.repeat(400), &greedy(4), None);
    assert!(
        matches!(overlong, Err(InferenceError::InputValidation(_))),
        "{overlong:?}"
    );
    assert_eq!(
        contexts_created_here(),
        before,
        "a request thread created a context"
    );
    assert_eq!(g.prepared_status().map(|s| s.live), Some(1));
}

#[test]
fn a_cancel_between_lease_and_first_checkpoint_stops_before_any_decode() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(1) else { return };
    let flag = Arc::new(AtomicBool::new(false));
    let raise = Arc::clone(&flag);
    test_hooks::on_next_lease(move || raise.store(true, Ordering::SeqCst));
    let stop = move || flag.load(Ordering::SeqCst);
    let before = contexts_created_here();
    let start = Instant::now();
    let r = g
        .run_unary(&LONG.repeat(60), &greedy(8), Some(&stop))
        .expect("stopped");
    // The first prefill chunk (up to 512 of ~900 tokens) alone takes far
    // longer than this bound: no decode ran.
    assert!(
        start.elapsed() < Duration::from_millis(150),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(
        (r.finish_reason, r.tokens_generated),
        (FinishReason::Cancelled, 0)
    );
    assert_eq!(contexts_created_here(), before);
    let pool = g.pool.get().expect("prepared").pool();
    let mut lease = pool.lease(&|| false, MAX_LEASE_WAIT).expect("returned");
    assert_eq!(
        lease.get_mut().seq0_positions(),
        (-1, -1),
        "verified-empty KV"
    );
}

#[test]
fn a_cancel_while_waiting_for_a_lease_creates_nothing() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(1) else { return };
    let pool = g.pool.get().expect("prepared").pool();
    let held = pool.lease(&|| false, MAX_LEASE_WAIT).expect("held");
    let flag = AtomicBool::new(false);
    let checks = AtomicUsize::new(0);
    let before = contexts_created_here();
    std::thread::scope(|s| {
        s.spawn(|| {
            // Wait-entry: check 1 is setup; check 2 is the lease's first poll,
            // taken only after it found no live slot. Publish the stop then.
            let start = Instant::now();
            while checks.load(Ordering::SeqCst) < 2 {
                assert!(start.elapsed() < Duration::from_secs(10), "never waited");
                std::thread::yield_now();
            }
            flag.store(true, Ordering::SeqCst);
        });
        let stop = || {
            checks.fetch_add(1, Ordering::SeqCst);
            flag.load(Ordering::SeqCst)
        };
        let r = g
            .run_unary("waits", &greedy(4), Some(&stop))
            .expect("stopped");
        assert_eq!(
            (r.finish_reason, r.tokens_generated),
            (FinishReason::Cancelled, 0)
        );
    });
    assert_eq!(contexts_created_here(), before);
    drop(held);
}

#[test]
fn a_reused_context_reproduces_a_fresh_one_for_every_sampler() {
    let _serial = test_fixture::serial();
    let Some(reused) = generator(1) else { return };
    let b = "Write one short sentence about rivers.";
    let configs = [greedy(24), cfg(24, 0.8, 0.9, 1.0), cfg(24, 0.7, 0.95, 1.3)];
    for c in &configs {
        let fresh = text(&generator(1).expect("fixture"), b, c);
        text(&reused, &LONG.repeat(10), c);
        assert_eq!(text(&reused, b, c), fresh, "reuse changed output for {c:?}");
    }
    let pool = reused.pool.get().expect("prepared").pool();
    let mut lease = pool.lease(&|| false, MAX_LEASE_WAIT).expect("lease");
    let ctx = lease.get_mut();
    assert_eq!(ctx.seq0_positions(), (-1, -1));
    assert_eq!(ctx.binding().n_seq_max, 1);
}

#[test]
fn tenant_b_never_sees_tenant_a() {
    let _serial = test_fixture::serial();
    let Some(shared) = generator(1) else { return };
    let b = "Reply with a short greeting.";
    let fresh = text(&generator(1).expect("fixture"), b, &greedy(32));
    text(&shared, &SECRET.repeat(8), &greedy(16));
    let after = text(&shared, b, &greedy(32));
    assert_eq!(after, fresh, "tenant B output depends on tenant A");
    let inner = shared.inner.as_ref().expect("loaded");
    let secret = inner.tokenize(SECRET).expect("tokenize");
    let out = inner.tokenize(&after).expect("tokenize");
    for window in secret.windows(8) {
        assert!(
            !out.windows(8).any(|w| w == window),
            "tenant A tokens leaked into B"
        );
    }
}

#[test]
fn a_reset_failure_discards_and_the_refiller_restores_service() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(1) else { return };
    let charged = g.memory_usage();
    let before = contexts_created_here();
    fail_next_resets(1);
    text(&g, "Answer in one word: yes.", &greedy(4));
    assert!(g.prepared_status().expect("status").discards >= 1);
    assert_eq!(g.memory_usage(), charged, "reservation stays charged");
    wait_live(&g, 1);
    text(&g, "Answer in one word: no.", &greedy(4));
    assert_eq!(
        contexts_created_here(),
        before,
        "refill ran on a request thread"
    );
}

#[test]
fn concurrent_requests_use_distinct_contexts_and_extra_ones_wait() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(2) else { return };
    let outs: Vec<String> = std::thread::scope(|s| {
        let a = s.spawn(|| text(&g, "Name a color.", &greedy(6)));
        let b = s.spawn(|| text(&g, "Name a fruit.", &greedy(6)));
        vec![a.join().expect("a"), b.join().expect("b")]
    });
    assert_eq!(outs[0], text(&g, "Name a color.", &greedy(6)));
    let pool = g.pool.get().expect("prepared").pool();
    let mut x = pool.lease(&|| false, MAX_LEASE_WAIT).expect("x");
    let mut y = pool.lease(&|| false, MAX_LEASE_WAIT).expect("y");
    let (px, py) = (x.get_mut() as *const _, y.get_mut() as *const _);
    assert_ne!(px, py, "two leases share a context");
    let third = pool.lease(&|| false, Duration::from_millis(30));
    assert_eq!(third.err(), Some(PoolError::Exhausted));
}

#[test]
fn dropping_a_generator_mid_refill_frees_contexts_and_weights() {
    let _serial = test_fixture::serial();
    let Some(g) = generator(1) else { return };
    let weak = Arc::downgrade(g.inner.as_ref().expect("loaded"));
    fail_next_resets(1);
    text(&g, "Answer in one word: ok.", &greedy(2));
    assert!(g.release_may_block(), "a refill is pending");
    drop(g);
    assert!(
        weak.upgrade().is_none(),
        "refiller or a context outlived the generator"
    );
}
