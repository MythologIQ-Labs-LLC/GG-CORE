//! Exact-instance embedded working-memory admission tests.
use super::*;
use crate::engine::{
    FinishReason, GenerationResult, InferenceCapability, InferenceConfig, InferenceInput,
    InferenceOutput,
};
use crate::memory::ResourceLimitsConfig;
use crate::models::ModelHandle;
use std::sync::Arc;

struct Probe(ResourceLimits);

#[async_trait::async_trait]
impl Model for Probe {
    fn model_id(&self) -> &str {
        "probe"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        0
    }
    fn working_memory_estimate(&self) -> Option<usize> {
        Some(100)
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, crate::engine::InferenceError> {
        assert_eq!(self.0.current_memory(), 100);
        assert_eq!(self.0.current_concurrent(), 1);
        Ok(InferenceOutput::Generation(GenerationResult {
            text: "ok".into(),
            tokens_generated: 1,
            finish_reason: FinishReason::Stop,
            prompt_tokens: None,
        }))
    }
    async fn unload(&mut self) -> Result<(), crate::engine::InferenceError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[tokio::test]
async fn embedded_admission_refuses_over_budget_and_releases_on_success() {
    let engine = InferenceEngine::new(4096);
    let limits = ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 100,
        max_total_memory: 100,
        max_concurrent: 1,
    });
    engine
        .register_model(
            "probe".into(),
            ModelHandle::new(1),
            Arc::new(Probe(limits.clone())),
        )
        .await;
    let resident = limits.reserve_resident(1).unwrap();
    let params = InferenceParams::default();
    let err = engine
        .run_embedded("probe", "hi", &params, Some(&limits))
        .await
        .unwrap_err();
    assert!(matches!(err, InferenceError::MemoryExceeded { .. }));
    assert_eq!(limits.current_concurrent(), 0);
    drop(resident);
    assert!(engine
        .run_embedded("probe", "hi", &params, Some(&limits))
        .await
        .is_ok());
    assert_eq!(limits.current_memory(), 0);
    assert_eq!(limits.current_concurrent(), 0);
}
