//! Speculative serving entry: eligibility (model-free) and, on the pinned
//! fixture, token equivalence with the plain decoder, fallback when the
//! draft has no free slot, and a stop before start.

use std::time::Instant;

use super::*;
use crate::engine::gguf::test_fixture;
use crate::engine::gguf::GgufConfig;
use crate::models::speculative_config::AdaptiveMode;

fn config(temperature: f32, repetition_penalty: f32, max: u32) -> InferenceConfig {
    InferenceConfig {
        max_tokens: Some(max),
        temperature,
        top_p: 1.0,
        top_k: 1,
        repetition_penalty,
        ..InferenceConfig::default()
    }
}

#[test]
fn only_temperature_zero_is_deterministic() {
    assert!(deterministic_sampling(&config(0.0, 1.0, 8)));
    assert!(
        deterministic_sampling(&config(0.0, 1.1, 8)),
        "penalty is replayed"
    );
    assert!(!deterministic_sampling(&config(0.7, 1.0, 8)));
    assert!(!deterministic_sampling(&config(0.01, 1.0, 8)));
}

#[test]
fn the_request_must_fit_with_a_draft_block_to_spare() {
    // prompt + max + max_draft + 1 seated token must stay below n_ctx.
    assert!(fits_context(2048, 100, 256, 4));
    assert!(fits_context(362, 100, 256, 4));
    assert!(!fits_context(361, 100, 256, 4));
    assert!(!fits_context(2048, 0, 1, 4), "empty prompt");
    assert!(!fits_context(u32::MAX, usize::MAX, 1, 4), "overflow");
}

fn generator(n_contexts: u32) -> Option<GgufGenerator> {
    let path = test_fixture::real_model()?;
    let cfg = GgufConfig {
        n_ctx: 1024,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts,
        ..Default::default()
    };
    Some(GgufGenerator::load("qwen".into(), path, &cfg).expect("load real fixture"))
}

fn active() -> AdaptiveSpeculativeConfig {
    AdaptiveSpeculativeConfig {
        enabled: true,
        mode: AdaptiveMode::Balanced,
        ..Default::default()
    }
}

const PROMPT: &str = "List the days of the week: Monday, Tuesday, Wednesday,";

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serial guard across this test's own runtime
async fn speculative_output_equals_the_plain_decoder() {
    let _serial = test_fixture::serial();
    // The draft is a second instance of the same weights: every proposal
    // goes through real verification and is normally accepted.
    let (Some(target), Some(draft)) = (generator(1), generator(1)) else {
        return;
    };
    let (spec, telemetry) = (active(), SpeculativeTelemetry::new());
    let run = SpeculativeRun {
        config: &spec,
        telemetry: &telemetry,
    };
    for penalty in [1.0, 1.1] {
        let cfg = config(0.0, penalty, 32);
        let t = Instant::now();
        let fast = target
            .speculative_unary(&draft, PROMPT, &cfg, run, None)
            .await
            .expect("speculative run")
            .expect("eligible with a free draft slot");
        let spec_time = t.elapsed();
        let t = Instant::now();
        let plain = target.run_unary(PROMPT, &cfg, None).expect("plain run");
        eprintln!(
            "speculative {spec_time:?} vs plain {:?} (penalty {penalty})",
            t.elapsed()
        );
        assert_eq!(fast.text, plain.text, "penalty {penalty}");
        assert_eq!(fast.tokens_generated, plain.tokens_generated);
        assert_eq!(fast.finish_reason, plain.finish_reason);
    }
    assert!(
        telemetry.snapshot().verification_steps > 0,
        "the verify path actually ran"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serial guard across this test's own runtime
async fn no_free_draft_slot_falls_back_to_the_plain_path() {
    let _serial = test_fixture::serial();
    let (Some(target), Some(draft)) = (generator(1), generator(1)) else {
        return;
    };
    let (spec, telemetry) = (active(), SpeculativeTelemetry::new());
    let run = SpeculativeRun {
        config: &spec,
        telemetry: &telemetry,
    };
    let held = draft.try_lease_now().expect("draft's only slot");
    let out = target
        .speculative_unary(&draft, PROMPT, &config(0.0, 1.0, 8), run, None)
        .await
        .expect("no error");
    assert!(out.is_none(), "a busy draft is a miss, never a wait");
    drop(held);
    // The target lease was returned: the plain path still runs.
    assert!(target.run_unary(PROMPT, &config(0.0, 1.0, 4), None).is_ok());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serial guard across this test's own runtime
async fn sampled_requests_are_not_eligible() {
    let _serial = test_fixture::serial();
    let (Some(target), Some(draft)) = (generator(1), generator(1)) else {
        return;
    };
    let (spec, telemetry) = (active(), SpeculativeTelemetry::new());
    let run = SpeculativeRun {
        config: &spec,
        telemetry: &telemetry,
    };
    let out = target
        .speculative_unary(&draft, PROMPT, &config(0.7, 1.0, 8), run, None)
        .await
        .expect("no error");
    assert!(out.is_none());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serial guard across this test's own runtime
async fn a_stop_before_start_is_cancelled_without_decoding() {
    let _serial = test_fixture::serial();
    let (Some(target), Some(draft)) = (generator(1), generator(1)) else {
        return;
    };
    let (spec, telemetry) = (active(), SpeculativeTelemetry::new());
    let run = SpeculativeRun {
        config: &spec,
        telemetry: &telemetry,
    };
    let always = || true;
    let out = target
        .speculative_unary(&draft, PROMPT, &config(0.0, 1.0, 8), run, Some(&always))
        .await
        .expect("no error")
        .expect("a stopped request is answered, not passed on");
    assert_eq!(out.finish_reason, FinishReason::Cancelled);
    assert_eq!(out.tokens_generated, 0);
}
