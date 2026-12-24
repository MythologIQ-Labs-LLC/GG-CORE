//! Test-only transient-context entry points (unit-test crate only).
//!
//! Production requests run on prepared, leased contexts (`generator_pool`);
//! these wrappers keep the pre-pool unit tests exercising the same execution
//! code (`execute.rs`) on a context created per call. They are compiled only
//! under `cfg(test)`, so no production path can create a per-request context.

use super::super::prefill::StopCheck;
use super::super::stop_observe::setup_stop;
use super::LlamaBackendInner;
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError, StreamUsage};
use crate::security::stream_sanitizer::StreamSanitizer;

impl LlamaBackendInner {
    pub(crate) fn generate(
        &self,
        prompt: &str,
        config: &InferenceConfig,
    ) -> Result<GenerationResult, InferenceError> {
        self.generate_cancellable(prompt, config, None)
    }

    pub(crate) fn generate_cancellable(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        is_cancelled: StopCheck<'_>,
    ) -> Result<GenerationResult, InferenceError> {
        if setup_stop(is_cancelled) {
            return Ok(GenerationResult {
                text: String::new(),
                tokens_generated: 0,
                finish_reason: FinishReason::Cancelled,
                prompt_tokens: None,
            });
        }
        let mut ctx = self.create_context()?;
        self.generate_in(&mut ctx, prompt, config, is_cancelled)
    }

    pub(crate) fn generate_stream(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        is_cancelled: StopCheck<'_>,
        sanitizer: Option<&mut StreamSanitizer>,
    ) -> Result<StreamUsage, InferenceError> {
        if setup_stop(is_cancelled) {
            return Ok(StreamUsage::default());
        }
        let mut ctx = self.create_context()?;
        self.stream_in(&mut ctx, prompt, config, sender, is_cancelled, sanitizer)
    }
}
