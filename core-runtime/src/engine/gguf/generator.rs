//! GGUF-based text generation model.
//!
//! Wraps llama-cpp-2 for text generation tasks. Every request runs on a
//! context prepared at load and leased from this instance's pool
//! (`generator_pool.rs`); speculative accessors live in
//! `generator_speculative.rs` (Section 4 Razor).

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::engine::{
    GenerationResult, InferenceCapability, InferenceConfig, InferenceError, InferenceInput,
    InferenceOutput,
};

/// GGUF text generation model using llama-cpp-2.
pub struct GgufGenerator {
    pub(super) model_id: String,
    pub(super) memory_bytes: AtomicUsize,
    #[cfg(feature = "gguf")]
    pub(super) inner: Option<std::sync::Arc<super::backend::LlamaBackendInner>>,
    /// Prepared contexts, set exactly once before the model can be served.
    #[cfg(feature = "gguf")]
    pub(super) pool: std::sync::OnceLock<super::generator_pool::Pool>,
    /// Reservation provenance of the prepared contexts; unset when they were
    /// prepared by the public, unadmitted [`Self::load`] (plan v4 G).
    #[cfg(feature = "gguf")]
    admission: std::sync::OnceLock<crate::memory::SlotAdmission>,
}

impl GgufGenerator {
    /// Create a new generator (no model loaded yet).
    pub fn new(model_id: String, _context_size: u32) -> Self {
        Self {
            model_id,
            memory_bytes: AtomicUsize::new(0),
            #[cfg(feature = "gguf")]
            inner: None,
            #[cfg(feature = "gguf")]
            pool: std::sync::OnceLock::new(),
            #[cfg(feature = "gguf")]
            admission: std::sync::OnceLock::new(),
        }
    }

    /// Load a model and prepare `config.n_contexts` contexts **without**
    /// memory admission (tests, unlimited embedding). It records no
    /// admission, so every limits-bearing lifecycle refuses the result;
    /// admitted loads go through `models::prepare_model_with_spec` (plan v4 §6).
    #[cfg(feature = "gguf")]
    pub fn load(
        model_id: String,
        path: &std::path::Path,
        config: &super::GgufConfig,
    ) -> Result<Self, InferenceError> {
        let generator = Self::load_unprepared(model_id, path, config)?;
        generator.prepare_pool(config.n_contexts as usize)?;
        Ok(generator)
    }

    /// Load weights only; no context exists until `prepare_slots`.
    #[cfg(feature = "gguf")]
    pub fn load_unprepared(
        model_id: String,
        path: &std::path::Path,
        config: &super::GgufConfig,
    ) -> Result<Self, InferenceError> {
        let inner = super::backend::LlamaBackendInner::load(path, config)?;
        let mut generator = Self::new(model_id, config.n_ctx);
        generator.memory_bytes = AtomicUsize::new(inner.model_size());
        generator.inner = Some(std::sync::Arc::new(inner));
        Ok(generator)
    }

    /// Generate text with optional cooperative cancellation.
    fn generate_text_cancellable(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        is_cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<GenerationResult, InferenceError> {
        if prompt.is_empty() {
            return Err(InferenceError::InputValidation(
                "prompt cannot be empty".into(),
            ));
        }
        #[cfg(feature = "gguf")]
        {
            self.run_unary(prompt, config, is_cancelled)
        }
        #[cfg(not(feature = "gguf"))]
        {
            let _ = (config, is_cancelled);
            Err(InferenceError::ModelError(format!(
                "model '{}' not loaded - cannot generate",
                self.model_id
            )))
        }
    }

    /// Stream tokens for a prompt, sending each to the channel. The usage
    /// describes the stream only when it was not stopped or truncated.
    #[cfg(feature = "gguf")]
    pub fn generate_stream(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        is_cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
        sanitizer: Option<&mut crate::security::stream_sanitizer::StreamSanitizer>,
    ) -> Result<crate::engine::StreamUsage, InferenceError> {
        self.run_stream(prompt, config, sender, is_cancelled, sanitizer)
    }

    /// Format chat messages into a prompt string.
    fn format_chat_prompt(&self, messages: &[crate::engine::ChatMessage]) -> String {
        let total: usize = messages.iter().map(|m| m.content.len()).sum();
        // "<|assistant|>" (13) + "<|end|>\n" (8) per message, plus the final tag.
        let mut prompt = String::with_capacity(total + messages.len() * 21 + 13);
        for msg in messages {
            prompt.push_str(match msg.role {
                crate::engine::ChatRole::System => "<|system|>",
                crate::engine::ChatRole::User => "<|user|>",
                crate::engine::ChatRole::Assistant => "<|assistant|>",
            });
            prompt.push_str(&msg.content);
            prompt.push_str("<|end|>\n");
        }
        prompt.push_str("<|assistant|>");
        prompt
    }

    pub(super) fn prompt_of(&self, input: &InferenceInput) -> Result<String, InferenceError> {
        match input {
            InferenceInput::Text(p) => Ok(p.clone()),
            InferenceInput::ChatMessages(msgs) => Ok(self.format_chat_prompt(msgs)),
            InferenceInput::TextBatch(_) => Err(InferenceError::CapabilityNotSupported(
                "batch generation not supported".into(),
            )),
        }
    }
}

#[async_trait::async_trait]
impl crate::engine::Model for GgufGenerator {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }

    fn memory_usage(&self) -> usize {
        self.memory_bytes.load(Ordering::SeqCst)
    }

    #[cfg(feature = "gguf")]
    fn working_memory_estimate(&self) -> Option<usize> {
        self.pooled_working_estimate()
    }

    #[cfg(feature = "gguf")]
    fn prepared_slot_bytes(&self) -> Option<usize> {
        self.inner.as_ref().map(|i| i.working_memory_estimate())
    }

    #[cfg(feature = "gguf")]
    fn prepare_slots(
        &self,
        capacity: usize,
        admission: crate::memory::SlotAdmission,
    ) -> Result<(), InferenceError> {
        self.prepare_pool(capacity)?;
        // `prepare_pool` succeeds once per instance, so this set cannot race.
        let _ = self.admission.set(admission);
        Ok(())
    }

    #[cfg(feature = "gguf")]
    fn slots_admitted_by(&self, reservation: Option<&crate::memory::ResidentGuard>) -> bool {
        self.pool.get().is_none()
            || reservation.is_some_and(|g| self.admission.get().is_some_and(|a| a.held_by(g)))
    }

    #[cfg(feature = "gguf")]
    fn release_may_block(&self) -> bool {
        self.pool
            .get()
            .is_some_and(|p| p.pool().release_may_block())
    }

    async fn infer(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        self.infer_cancellable(input, config, None).await
    }

    async fn infer_cancellable(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
        is_cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<InferenceOutput, InferenceError> {
        input.validate()?;
        config.validate()?;
        let prompt = self.prompt_of(input)?;
        let result = self.generate_text_cancellable(&prompt, config, is_cancelled)?;
        Ok(InferenceOutput::Generation(result))
    }

    async fn unload(&mut self) -> Result<(), InferenceError> {
        self.memory_bytes.store(0, Ordering::SeqCst);
        #[cfg(feature = "gguf")]
        {
            // Join the refiller and free every context before the weights.
            drop(self.pool.take());
            self.inner = None;
        }
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
