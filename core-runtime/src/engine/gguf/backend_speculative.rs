//! Speculative-decoding helpers (split from `backend.rs`, Section 4 Razor).
//!
//! These keep per-call contexts and are reachable only through
//! `InferenceEngine::run` with `advanced` and active speculation (off by
//! default); the daemon worker path never reaches them (plan v4 §8).

use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;

use super::backend::{add_one, build_sampler, decode, ensure_prompt_room, LlamaBackendInner};
use super::prefill::decode_range;
use crate::engine::{InferenceConfig, InferenceError};

impl LlamaBackendInner {
    /// Generate N tokens from token IDs (for speculative decoding).
    pub fn generate_from_tokens(
        &self,
        context: &[u32],
        count: usize,
    ) -> Result<Vec<u32>, InferenceError> {
        let tokens: Vec<LlamaToken> = context.iter().map(|&t| LlamaToken(t as i32)).collect();
        let config = InferenceConfig::default();
        let mut ctx = self.create_context()?;
        ensure_prompt_room(&ctx, tokens.len())?;
        decode_range(&mut ctx, &tokens, 0, false)?;
        let mut batch = LlamaBatch::new(1, 1);
        let mut sampler = build_sampler(&config, self.model.n_vocab());
        sampler.accept_many(tokens.iter().copied());
        let mut out = Vec::with_capacity(count);
        let start_pos = tokens.len() as i32;
        let limit = count.min(ctx.n_ctx() as usize - tokens.len());
        for offset in 0..limit {
            let pos = start_pos + offset as i32;
            let tok = sampler.sample(&ctx, -1);
            sampler.accept(tok);
            if self.model.vocab().is_eog(tok) {
                break;
            }
            out.push(tok.0 as u32);
            if offset + 1 == limit {
                break;
            }
            batch.clear();
            add_one(&mut batch, tok, pos)?;
            decode(&mut ctx, &mut batch)?;
        }
        Ok(out)
    }

    /// Verify draft tokens against model (for speculative decoding).
    #[cfg(feature = "advanced")]
    pub fn verify_tokens(
        &self,
        context: &[u32],
        draft: &[u32],
    ) -> Result<crate::engine::speculative_types::VerifyResult, InferenceError> {
        use crate::engine::speculative_types::VerifyResult;

        if draft.is_empty() {
            return Ok(VerifyResult::accept_all(0));
        }
        if context.is_empty() {
            return Err(InferenceError::InputValidation(
                "speculative verification requires non-empty context".into(),
            ));
        }
        let mut ctx = self.create_context()?;
        let total = context.len().checked_add(draft.len()).ok_or_else(|| {
            InferenceError::InputValidation("speculative context length overflow".into())
        })?;
        if total > ctx.n_ctx() as usize {
            return Err(InferenceError::InputValidation(
                "speculative context exceeds model context window".into(),
            ));
        }
        // All draft logits must remain available after one decode. Decode the
        // preceding context in bounded chunks, then decode its last token
        // together with the draft. A huge draft fails without a native assert.
        if draft.len() >= ctx.n_batch().min(ctx.n_ubatch()) as usize {
            return Err(InferenceError::InputValidation(
                "speculative draft exceeds the supported decode batch".into(),
            ));
        }
        let context_tokens: Vec<LlamaToken> =
            context.iter().map(|&t| LlamaToken(t as i32)).collect();
        decode_range(&mut ctx, &context_tokens[..context.len() - 1], 0, false)?;
        let mut batch = LlamaBatch::new(draft.len() + 1, 1);
        batch
            .add(
                context_tokens[context.len() - 1],
                (context.len() - 1) as i32,
                &[0],
                true,
            )
            .map_err(|e| InferenceError::ModelError(format!("batch: {e}")))?;
        for (i, &tok) in draft.iter().enumerate() {
            batch
                .add(
                    LlamaToken(tok as i32),
                    (context.len() + i) as i32,
                    &[0],
                    true,
                )
                .map_err(|e| InferenceError::ModelError(format!("batch: {e}")))?;
        }
        decode(&mut ctx, &mut batch)?;
        let mut sampler = build_sampler(&InferenceConfig::default(), self.model.n_vocab());
        for (i, &draft_tok) in draft.iter().enumerate() {
            // A logit index is relative to this batch, not the absolute KV position.
            let predicted = sampler.sample(&ctx, i as i32);
            sampler.accept(predicted);
            if predicted.0 as u32 != draft_tok {
                return Ok(VerifyResult::diverge_at(i, predicted.0 as u32));
            }
        }
        Ok(VerifyResult::accept_all(draft.len()))
    }
}
