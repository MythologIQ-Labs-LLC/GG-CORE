//! Reuse-scope dispatch: a scope changes execution only for a GGUF model
//! with prefix reuse enabled; `None`, and every other model, run exactly
//! the unscoped `Model::infer_cancellable` path.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::*;
use crate::engine::{GenerationResult, InferenceCapability, InferenceError as BackendError};
use crate::models::ModelHandle;

const SCOPE: ReuseScope = [0x3C; 32];

/// Records every backend call; a non-GGUF model.
#[derive(Default)]
struct Recorder {
    calls: AtomicUsize,
    seen: Mutex<Vec<(String, Option<u32>)>>,
}

#[async_trait::async_trait]
impl Model for Recorder {
    fn model_id(&self) -> &str {
        "recorder"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        1
    }
    async fn infer(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
    ) -> Result<InferenceOutput, BackendError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let InferenceInput::Text(prompt) = input else {
            panic!("the engine always sends text");
        };
        self.seen
            .lock()
            .unwrap()
            .push((prompt.clone(), config.max_tokens));
        Ok(InferenceOutput::Generation(GenerationResult {
            text: format!("echo:{prompt}"),
            tokens_generated: 2,
            finish_reason: FinishReason::Stop,
            prompt_tokens: Some(3),
        }))
    }
    async fn unload(&mut self) -> Result<(), BackendError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

async fn engine_with(model: Arc<Recorder>) -> InferenceEngine {
    let engine = InferenceEngine::new(4096);
    engine
        .register_model("m".into(), ModelHandle::new(1), model)
        .await;
    engine
}

fn params() -> InferenceParams {
    InferenceParams {
        max_tokens: 7,
        ..InferenceParams::default()
    }
}

#[tokio::test]
async fn a_scope_on_a_non_gguf_model_runs_the_unscoped_path() {
    let model = Arc::new(Recorder::default());
    let engine = engine_with(Arc::clone(&model)).await;
    let control = StopControl::default();
    let plain = engine
        .run_controlled("m", "hello", &params(), &control, None)
        .await
        .expect("unscoped");
    let scoped = engine
        .run_scoped("m", "hello", &params(), &control, None, Some(SCOPE))
        .await
        .expect("scoped");
    assert_eq!(model.calls.load(Ordering::SeqCst), 2);
    assert_eq!(plain.output, scoped.output);
    assert_eq!(plain.tokens_generated, scoped.tokens_generated);
    assert_eq!(plain.prompt_tokens, scoped.prompt_tokens);
    let seen = model.seen.lock().unwrap();
    assert_eq!(seen[0], seen[1], "same input and config either way");
    assert_eq!(seen[0], ("hello".to_string(), Some(7)));
}

#[tokio::test]
async fn none_scope_is_exactly_infer_cancellable() {
    let model: Arc<dyn Model> = Arc::new(Recorder::default());
    let input = InferenceInput::Text("p".into());
    let config = InferenceConfig::default();
    let never = || false;
    let direct = model.infer_cancellable(&input, &config, Some(&never)).await;
    let routed = infer_output(&model, &input, &config, &never, None).await;
    let (Ok(InferenceOutput::Generation(a)), Ok(InferenceOutput::Generation(b))) = (direct, routed)
    else {
        panic!("both paths generate");
    };
    assert_eq!(a.text, b.text);
    assert_eq!(a.finish_reason, b.finish_reason);
}

#[tokio::test]
async fn a_stop_still_wins_over_a_scoped_request() {
    let model = Arc::new(Recorder::default());
    let engine = engine_with(Arc::clone(&model)).await;
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let control = StopControl::new(Some(flag), None, 0);
    let result = engine
        .run_scoped("m", "hello", &params(), &control, None, Some(SCOPE))
        .await;
    assert!(matches!(result, Err(InferenceError::Cancelled)));
    assert_eq!(model.calls.load(Ordering::SeqCst), 0, "never executed");
}

#[cfg(feature = "gguf")]
#[test]
fn reuse_target_needs_a_scope_and_an_enabled_gguf_model() {
    let recorder = Recorder::default();
    assert!(reuse_target(&recorder, Some(SCOPE)).is_none(), "not GGUF");
    // An unloaded generator has no prefix-cache policy: plain path.
    let generator = crate::engine::gguf::GgufGenerator::new("g".into(), 512);
    assert!(!generator.prefix_cache_enabled());
    assert!(reuse_target(&generator, Some(SCOPE)).is_none());
    assert!(reuse_target(&generator, None).is_none());
}
