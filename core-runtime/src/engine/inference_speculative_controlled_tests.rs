//! Operator speculation wiring on the engine: configuration, draft lookup
//! through the admission fence (model-free, unloaded generators), and on
//! the pinned fixture, a fenced draft falling back while an open one runs.

use std::sync::atomic::AtomicBool;

use super::*;
use crate::engine::gguf::GgufGenerator;
use crate::models::ModelHandle;

async fn engine_with(mode: &SpeculativeMode, ids: &[&str]) -> InferenceEngine {
    let mut engine = InferenceEngine::new(4096);
    engine
        .configure_operator_speculation(mode)
        .expect("configure");
    for (i, id) in ids.iter().enumerate() {
        let model: Arc<dyn Model> = Arc::new(GgufGenerator::new((*id).into(), 512));
        engine
            .register_model((*id).into(), ModelHandle::new(i as u64 + 1), model)
            .await;
    }
    engine
}

fn draft(id: &str) -> SpeculativeMode {
    SpeculativeMode::Draft(id.into())
}

#[tokio::test]
async fn off_is_the_default_and_finds_no_draft() {
    let engine = engine_with(&SpeculativeMode::Off, &["t", "d"]).await;
    assert!(!engine.spec_config.is_active());
    assert!(engine.admitted_operator_draft("t").await.is_none());
}

#[test]
fn mtp_is_refused() {
    let mut engine = InferenceEngine::new(4096);
    assert!(engine
        .configure_operator_speculation(&SpeculativeMode::Mtp)
        .is_err());
    assert!(!engine.spec_config.is_active());
}

#[tokio::test]
async fn the_operator_draft_serves_every_other_target() {
    let engine = engine_with(&draft("d"), &["t", "u", "d"]).await;
    assert!(engine.spec_config.is_active());
    let d = engine.get_model("d").await.unwrap();
    for target in ["t", "u"] {
        let found = engine.admitted_operator_draft(target).await.expect("draft");
        assert!(Arc::ptr_eq(&found, &d), "{target}");
    }
    assert!(
        engine.admitted_operator_draft("d").await.is_none(),
        "a model never drafts for itself"
    );
}

#[tokio::test]
async fn a_fenced_draft_is_a_miss_until_the_fence_drops() {
    let engine = engine_with(&draft("d"), &["t", "d"]).await;
    let (fence, _count) = engine.fence_admissions("d").await.expect("fence");
    assert!(engine.admitted_operator_draft("t").await.is_none());
    drop(fence);
    assert!(engine.admitted_operator_draft("t").await.is_some());
}

#[tokio::test]
async fn an_unregistered_draft_is_a_miss() {
    let engine = engine_with(&draft("missing"), &["t"]).await;
    assert!(engine.admitted_operator_draft("t").await.is_none());
}

#[tokio::test]
async fn an_unloaded_target_falls_through_to_the_plain_path() {
    let engine = engine_with(&draft("d"), &["t", "d"]).await;
    let target = engine.get_model("t").await.unwrap();
    let control = StopControl::from_timeout(Some(Arc::new(AtomicBool::new(false))), None);
    let params = InferenceParams {
        temperature: 0.0,
        ..InferenceParams::default()
    };
    let out = engine
        .try_speculative_controlled(
            "t",
            &target,
            "hello",
            &params,
            &control,
            (None, None, false),
        )
        .await;
    assert!(out.is_none(), "not eligible -> None, never an error");
}

/// An engine with two loaded instances of the fixture: target `t`, draft `d`.
async fn real_engine(path: &std::path::Path) -> InferenceEngine {
    let cfg = crate::engine::gguf::GgufConfig {
        n_ctx: 1024,
        n_threads: 4,
        n_contexts: 1,
        ..Default::default()
    };
    let mut engine = InferenceEngine::new(4096);
    engine.configure_operator_speculation(&draft("d")).unwrap();
    for (i, id) in ["t", "d"].into_iter().enumerate() {
        let model = GgufGenerator::load(id.into(), path, &cfg).expect("load real fixture");
        engine
            .register_model(id.into(), ModelHandle::new(i as u64 + 1), Arc::new(model))
            .await;
    }
    engine
}

/// The model's own path, never speculative (even once run_controlled is).
async fn plain(target: &Arc<dyn Model>, prompt: &str, params: &InferenceParams) -> (String, usize) {
    let input = crate::engine::InferenceInput::Text(prompt.into());
    match target.infer(&input, &params.to_config()).await {
        Ok(crate::engine::InferenceOutput::Generation(gen)) => {
            (gen.text, gen.tokens_generated as usize)
        }
        other => panic!("plain run: {other:?}"),
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serial guard across this test's own runtime
async fn real_fenced_draft_falls_back_and_open_draft_matches_plain() {
    let Some(path) = crate::engine::gguf::test_fixture::real_model() else {
        return;
    };
    let _serial = crate::engine::gguf::test_fixture::serial();
    let engine = real_engine(path).await;
    let target = engine.get_model("t").await.unwrap();
    let control = StopControl::from_timeout(None, None);
    let params = InferenceParams {
        max_tokens: 16,
        temperature: 0.0,
        top_k: 1,
        ..InferenceParams::default()
    };
    let prompt = "Count: one, two, three,";

    let fence = engine.fence_admissions("d").await.expect("fence");
    let fenced = engine
        .try_speculative_controlled("t", &target, prompt, &params, &control, (None, None, false))
        .await;
    assert!(fenced.is_none(), "fenced draft -> plain path");
    drop(fence);

    let limited = engine
        .try_speculative_controlled(
            "t",
            &target,
            prompt,
            &params,
            &control,
            (Some(0), None, false),
        )
        .await;
    assert!(limited.is_none(), "insufficient scratch -> plain path");
    assert_eq!(engine.speculative_snapshot().verification_steps, 0);

    let spec = engine
        .try_speculative_controlled("t", &target, prompt, &params, &control, (None, None, false))
        .await
        .expect("open draft speculates")
        .expect("speculative run");
    let (text, tokens) = plain(&target, prompt, &params).await;
    assert_eq!((spec.output, spec.tokens_generated), (text, tokens));
    assert!(engine.speculative_snapshot().verification_steps > 0);
}

#[test]
fn speculative_scratch_pressure_falls_back_without_leaking_admission() {
    use crate::memory::{ResourceLimits, ResourceLimitsConfig};
    let limits = ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 100,
        max_total_memory: 100,
        max_concurrent: 1,
    });
    limits.set_per_call_ceiling(50).unwrap();
    let mut guard = limits.try_acquire_working(10).unwrap();
    assert!(!admit_scratch(41, (Some(100), Some(&mut guard))));
    assert!(!admit_scratch(21, (Some(20), Some(&mut guard))));
    assert_eq!(limits.current_memory(), 10);
    assert!(admit_scratch(40, (Some(100), Some(&mut guard))));
    assert_eq!(
        (limits.current_memory(), limits.current_concurrent()),
        (50, 1)
    );
    drop(guard);
    assert_eq!(
        (limits.current_memory(), limits.current_concurrent()),
        (0, 0)
    );
}
