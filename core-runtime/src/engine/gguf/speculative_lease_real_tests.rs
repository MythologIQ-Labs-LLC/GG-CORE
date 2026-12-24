//! Real-model checks of the leased speculative session: the replayed chain
//! matches the plain decoder, verification accepts the true continuation
//! and rejects at the first wrong token, and every rollback leaves the KV
//! holding exactly the committed context. Skips on an LFS pointer unless
//! GG_CORE_REQUIRE_REAL_MODEL=1.

use super::super::generator_pool::MAX_LEASE_WAIT;
use super::super::test_fixture;
use super::super::{GgufConfig, GgufGenerator};
use super::*;
use crate::engine::InferenceConfig;

fn generator() -> Option<GgufGenerator> {
    let path = test_fixture::real_model()?;
    let cfg = GgufConfig {
        n_ctx: 1024,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts: 1,
        ..Default::default()
    };
    Some(GgufGenerator::load("qwen".into(), path, &cfg).expect("load real fixture"))
}

fn greedy(max: u32, repetition_penalty: f32) -> InferenceConfig {
    InferenceConfig {
        max_tokens: Some(max),
        temperature: 0.0,
        top_p: 1.0,
        top_k: 1,
        repetition_penalty,
        ..InferenceConfig::default()
    }
}

const PROMPT: &str = "The quick brown fox jumps over the lazy dog. The quick brown";

fn session<'g>(g: &'g GgufGenerator, config: &InferenceConfig, ids: &[u32]) -> LeasedKv<'g> {
    let lease = g
        .lease_bound(None, MAX_LEASE_WAIT, None)
        .expect("lease")
        .expect("not stopped");
    let replay = Replay {
        config: config.clone(),
        prompt_len: ids.len(),
    };
    let mut kv = LeasedKv::new(lease, Some(replay)).expect("clean slot");
    assert!(kv.prime(ids, None).expect("prime"));
    kv
}

fn kv_positions(kv: &mut LeasedKv<'_>) -> (i32, i32) {
    kv.lease.get_mut().seq0_positions()
}

/// `n` tokens from repeated `generate_one`, committing each to the context.
fn continuation(kv: &mut LeasedKv<'_>, ids: &[u32], n: usize) -> Vec<u32> {
    let mut context = ids.to_vec();
    for _ in 0..n {
        let tok = kv.generate_one(&context).expect("generate_one");
        context.push(tok);
    }
    context[ids.len()..].to_vec()
}

#[test]
fn replayed_chain_matches_the_plain_decoder() {
    let _serial = test_fixture::serial();
    let Some(g) = generator() else {
        return;
    };
    let ids = g.tokenize(PROMPT).expect("tokenize");
    for penalty in [1.0, 1.1] {
        let config = greedy(12, penalty);
        let spec = {
            let mut kv = session(&g, &config, &ids);
            continuation(&mut kv, &ids, 12)
        };
        let plain = g.run_unary(PROMPT, &config, None).expect("plain");
        let spec_text = g.detokenize(&spec).expect("detokenize");
        assert!(
            plain.text.starts_with(&spec_text) || spec_text.starts_with(&plain.text),
            "penalty {penalty}: speculative {spec_text:?} vs plain {:?}",
            plain.text
        );
    }
}

#[test]
fn verify_accepts_the_continuation_and_rolls_back() {
    let _serial = test_fixture::serial();
    let Some(g) = generator() else {
        return;
    };
    let ids = g.tokenize(PROMPT).expect("tokenize");
    let config = greedy(8, 1.0);
    let mut kv = session(&g, &config, &ids);
    let truth = continuation(&mut kv, &ids, 4);
    let base = ids.len() as i32;

    let all = kv.verify(&ids, &truth).expect("verify");
    assert_eq!((all.accepted_count, all.correction_token), (4, None));
    assert_eq!(kv_positions(&mut kv), (0, base - 1), "draft rolled back");

    let wrong = truth[1].wrapping_add(1);
    let bad = kv
        .verify(&ids, &[truth[0], wrong, truth[2]])
        .expect("verify");
    assert_eq!(
        (bad.accepted_count, bad.correction_token),
        (1, Some(truth[1]))
    );
    assert_eq!(
        kv_positions(&mut kv),
        (0, base - 1),
        "rejected draft rolled back"
    );
}

#[test]
fn draft_block_is_the_greedy_continuation_and_rolls_back() {
    let _serial = test_fixture::serial();
    let Some(g) = generator() else {
        return;
    };
    let ids = g.tokenize(PROMPT).expect("tokenize");
    let config = greedy(8, 1.0);
    let mut kv = session(&g, &config, &ids);
    let truth = continuation(&mut kv, &ids, 4);
    let block = kv.draft_block(&ids, 4).expect("draft");
    assert_eq!(block, truth, "greedy draft equals the greedy continuation");
    assert_eq!(kv_positions(&mut kv), (0, ids.len() as i32 - 1));
}
