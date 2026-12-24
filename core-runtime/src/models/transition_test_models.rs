//! Fake model weights for the cold-switch tests (sidecar of
//! `transition_test_support.rs`, Section 4 Razor). [`Weights`] is the plain
//! text-generation stand-in; [`Tasked`] serves whatever capabilities a fake
//! target declares, so a GGUF-to-ONNX task change is exercised model-free.

use crate::engine::{
    GenerationResult, InferenceCapability, InferenceConfig, InferenceError as EngineError,
    InferenceInput, InferenceOutput, Model,
};

pub(in crate::models::transition) struct Weights(pub(in crate::models::transition) usize);

#[async_trait::async_trait]
impl Model for Weights {
    fn model_id(&self) -> &str {
        "w"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        self.0
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, EngineError> {
        Ok(InferenceOutput::Generation(GenerationResult {
            text: String::new(),
            tokens_generated: 0,
            finish_reason: crate::engine::FinishReason::MaxTokens,
            prompt_tokens: None,
        }))
    }
    async fn unload(&mut self) -> Result<(), EngineError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A fake model serving exactly `caps` (an ONNX embedder stand-in, say).
pub(in crate::models::transition) struct Tasked {
    pub(in crate::models::transition) memory: usize,
    pub(in crate::models::transition) caps: Vec<InferenceCapability>,
}

#[async_trait::async_trait]
impl Model for Tasked {
    fn model_id(&self) -> &str {
        "tasked"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &self.caps
    }
    fn memory_usage(&self) -> usize {
        self.memory
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, EngineError> {
        // A text-generation fake serves like [`Weights`] (the fence tests run
        // inference on A); other tasks are registration-only stand-ins.
        if self.caps.contains(&InferenceCapability::TextGeneration) {
            return Ok(InferenceOutput::Generation(GenerationResult {
                text: String::new(),
                tokens_generated: 0,
                finish_reason: crate::engine::FinishReason::MaxTokens,
                prompt_tokens: None,
            }));
        }
        Err(EngineError::ModelError(
            "fake target serves no inference".into(),
        ))
    }
    async fn unload(&mut self) -> Result<(), EngineError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
