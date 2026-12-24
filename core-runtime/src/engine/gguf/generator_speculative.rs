//! Speculative-decoding accessors of `GgufGenerator` (split from
//! `generator.rs`, Section 4 Razor). These paths keep per-call or
//! per-session contexts and are outside the prepared pool (plan v4 §8).

use super::generator::GgufGenerator;
use crate::engine::InferenceError;

impl GgufGenerator {
    fn require_inner(&self) -> Result<&super::backend::LlamaBackendInner, InferenceError> {
        self.inner
            .as_deref()
            .ok_or_else(|| InferenceError::ModelError("no model loaded".into()))
    }

    /// Generate N tokens from token context (for speculative decoding).
    pub async fn generate_tokens(
        &self,
        context: &[u32],
        count: usize,
    ) -> Result<Vec<u32>, InferenceError> {
        self.require_inner()?.generate_from_tokens(context, count)
    }

    /// Verify draft tokens against model (for speculative decoding).
    #[cfg(feature = "advanced")]
    pub async fn verify_draft_tokens(
        &self,
        context: &[u32],
        draft: &[u32],
    ) -> Result<crate::engine::speculative_types::VerifyResult, InferenceError> {
        self.require_inner()?.verify_tokens(context, draft)
    }

    /// Get EOS token ID (for speculative decoding).
    #[cfg(feature = "advanced")]
    pub fn eos_token_id(&self) -> Option<u32> {
        self.inner.as_ref().and_then(|i| i.eos_token())
    }

    /// Share the loaded backend for a persistent speculative session (B-21f KV reuse).
    #[cfg(feature = "advanced")]
    pub fn backend_arc(&self) -> Option<std::sync::Arc<super::backend::LlamaBackendInner>> {
        self.inner.clone()
    }

    /// Tokenize a prompt into token ids (for the speculative decode path, B-21c).
    #[cfg(feature = "advanced")]
    pub fn tokenize(&self, text: &str) -> Result<Vec<u32>, InferenceError> {
        let tokens = self.require_inner()?.tokenize(text)?;
        Ok(tokens.into_iter().map(|t| t.0 as u32).collect())
    }

    /// Detokenize token ids back into text (for the speculative decode path, B-21c).
    #[cfg(feature = "advanced")]
    pub fn detokenize(&self, tokens: &[u32]) -> Result<String, InferenceError> {
        use llama_cpp_2::token::LlamaToken;
        let lt: Vec<LlamaToken> = tokens.iter().map(|&t| LlamaToken(t as i32)).collect();
        self.require_inner()?.detokenize(&lt)
    }
}
