//! Request execution on a caller-supplied (prepared, leased) context.
//!
//! Split from `backend.rs` (Section 4 Razor). These functions never create
//! a llama context: production callers pass a context leased from the
//! model's prepared pool (`generator_pool`), so a stop is never stuck behind
//! llama.cpp's uninterruptible context reserve (#226 N7 R5). Stop checks are
//! unchanged: before every prefill chunk and once per generated token.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;

use super::backend::{add_one, build_sampler, decode, ensure_prompt_room, LlamaBackendInner};
use super::prefill::StopCheck;
use super::stop_observe::{may_flush_stream, stopped, Phase};
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError, StreamUsage};
use crate::security::stream_sanitizer::StreamSanitizer;

impl LlamaBackendInner {
    /// Unary generation on `ctx`, which must be empty (a verified reset or
    /// fresh). Stopping returns `FinishReason::Cancelled`.
    pub(super) fn generate_in(
        &self,
        ctx: &mut LlamaContext<'_>,
        prompt: &str,
        config: &InferenceConfig,
        is_cancelled: StopCheck<'_>,
    ) -> Result<GenerationResult, InferenceError> {
        let tokens = self.tokenize(prompt)?;
        let max_tok = config.max_tokens.unwrap_or(256);
        let (out_tokens, reason) = self.sample_loop(ctx, &tokens, max_tok, config, is_cancelled)?;
        self.generation_result(&out_tokens, reason, tokens.len())
    }

    /// Detokenize generated tokens into the unary result.
    pub(super) fn generation_result(
        &self,
        out_tokens: &[LlamaToken],
        reason: FinishReason,
        prompt_tokens: usize,
    ) -> Result<GenerationResult, InferenceError> {
        let text = self.detokenize(out_tokens)?;
        let count = u32::try_from(out_tokens.len()).unwrap_or(u32::MAX);
        Ok(GenerationResult {
            text,
            tokens_generated: count,
            finish_reason: reason,
            prompt_tokens: u32::try_from(prompt_tokens).ok(),
        })
    }

    /// Stream tokens on `ctx`. A stop between prefill chunks or tokens ends
    /// the stream; the caller reports the reason (and ignores the usage).
    pub(super) fn stream_in(
        &self,
        ctx: &mut LlamaContext<'_>,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        is_cancelled: StopCheck<'_>,
        sanitizer: Option<&mut StreamSanitizer>,
    ) -> Result<StreamUsage, InferenceError> {
        let tokens = self.tokenize(prompt)?;
        ensure_prompt_room(ctx, tokens.len())?;
        if !self.prefill(ctx, &tokens, is_cancelled)? {
            return Ok(StreamUsage::default());
        }
        self.stream_loop(ctx, &tokens, config, sender, is_cancelled, sanitizer, None)
    }

    /// Streaming decode after a full prefill; `track` receives decoded tokens.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stream_loop(
        &self,
        ctx: &mut LlamaContext<'_>,
        tokens: &[LlamaToken],
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        is_cancelled: StopCheck<'_>,
        mut sanitizer: Option<&mut StreamSanitizer>,
        mut track: Option<&mut Vec<LlamaToken>>,
    ) -> Result<StreamUsage, InferenceError> {
        let limit =
            (config.max_tokens.unwrap_or(256) as usize).min(ctx.n_ctx() as usize - tokens.len());
        let mut batch = LlamaBatch::new(1, 1);
        let mut sampler = build_sampler(config, self.model.n_vocab());
        sampler.accept_many(tokens.iter().copied());
        let start_pos = tokens.len() as i32;
        let mut acc: Vec<LlamaToken> = Vec::new();
        let (mut emitted, mut output_open, mut eog) = (0usize, true, false);
        let mut timing = super::phase_metrics::Decode::default();
        for offset in 0..limit {
            if stopped(is_cancelled, Phase::Decode, offset, 0) {
                output_open = false;
                break;
            }
            let tok = sampler.sample(ctx, -1); // also accepts it (#289)
            let is_eog = self.model.vocab().is_eog(tok);
            if sender.performance_trace_id().is_some() {
                crate::telemetry::native_request_trace::sampled(!is_eog);
            }
            if !self.emit_token(sender, sanitizer.as_deref_mut(), tok, &mut acc)? {
                output_open = false;
                break;
            }
            (emitted, eog) = (offset + 1, is_eog);
            if eog || offset + 1 == limit {
                break;
            }
            let start = std::time::Instant::now();
            commit(ctx, &mut batch, tok, start_pos + offset as i32, &mut track)?;
            timing.record(start.elapsed());
        }
        self.finish_stream(sender, sanitizer, &acc, is_cancelled, emitted, output_open)?;
        Ok(StreamUsage::measured(tokens.len(), emitted, eog))
    }

    /// A stopped producer, disconnected reader or stalled channel must never
    /// run the withheld-text flush: it may be expensive and tries to enqueue
    /// more output after the stream was already abandoned.
    fn finish_stream(
        &self,
        sender: &crate::engine::TokenStreamSender,
        sanitizer: Option<&mut StreamSanitizer>,
        acc: &[LlamaToken],
        is_cancelled: StopCheck<'_>,
        emitted: usize,
        output_open: bool,
    ) -> Result<(), InferenceError> {
        if !may_flush_stream(!output_open, is_cancelled) {
            if output_open {
                let _ = stopped(is_cancelled, Phase::Decode, emitted, 0);
            }
            return Ok(());
        }
        self.flush_sanitizer(sender, sanitizer, acc, is_cancelled, emitted)
    }

    /// Emit one generated token. With a `sanitizer` present, the token is
    /// accumulated, detokenized, and egress-sanitized, and sanitized *text* is
    /// emitted so raw token ids never leave the runtime (B-24b); otherwise the raw
    /// token id is emitted. Returns `false` if the receiver is gone.
    fn emit_token(
        &self,
        sender: &crate::engine::TokenStreamSender,
        sanitizer: Option<&mut StreamSanitizer>,
        tok: LlamaToken,
        acc: &mut Vec<LlamaToken>,
    ) -> Result<bool, InferenceError> {
        match sanitizer {
            Some(san) => {
                acc.push(tok);
                let text = self.detokenize(acc)?;
                match san.push(&text) {
                    Some(chunk) => Ok(sender.text_blocking(chunk).is_ok()),
                    None => Ok(true),
                }
            }
            None => Ok(sender.token_blocking(tok.0 as u32).is_ok()),
        }
    }

    /// Terminal: sanitize and emit any withheld tail (B-24b flush).
    fn flush_sanitizer(
        &self,
        sender: &crate::engine::TokenStreamSender,
        sanitizer: Option<&mut StreamSanitizer>,
        acc: &[LlamaToken],
        is_cancelled: StopCheck<'_>,
        emitted: usize,
    ) -> Result<(), InferenceError> {
        if let Some(san) = sanitizer {
            // Recheck before detokenization and immediately before sending:
            // cancellation can race with final sanitizer processing.
            if stopped(is_cancelled, Phase::Decode, emitted, 0) {
                return Ok(());
            }
            let text = self.detokenize(acc)?;
            if let Some(tail) = san.flush(&text) {
                if stopped(is_cancelled, Phase::Decode, emitted, 0) {
                    return Ok(());
                }
                let _ = sender.text_blocking(tail);
            }
        }
        Ok(())
    }

    fn sample_loop(
        &self,
        ctx: &mut LlamaContext<'_>,
        tokens: &[LlamaToken],
        max_tok: u32,
        config: &InferenceConfig,
        is_cancelled: StopCheck<'_>,
    ) -> Result<(Vec<LlamaToken>, FinishReason), InferenceError> {
        ensure_prompt_room(ctx, tokens.len())?;
        if !self.prefill(ctx, tokens, is_cancelled)? {
            return Ok((Vec::new(), FinishReason::Cancelled));
        }
        self.decode_loop(ctx, tokens, max_tok, config, is_cancelled, None)
    }

    /// Unary decode after `tokens` were fully prefilled. `track` receives
    /// every generated token that was decoded into the KV.
    pub(super) fn decode_loop(
        &self,
        ctx: &mut LlamaContext<'_>,
        tokens: &[LlamaToken],
        max_tok: u32,
        config: &InferenceConfig,
        is_cancelled: StopCheck<'_>,
        mut track: Option<&mut Vec<LlamaToken>>,
    ) -> Result<(Vec<LlamaToken>, FinishReason), InferenceError> {
        let mut batch = LlamaBatch::new(1, 1);
        let mut sampler = build_sampler(config, self.model.n_vocab());
        sampler.accept_many(tokens.iter().copied());
        let mut out = Vec::new();
        let start_pos = tokens.len() as i32;
        // The final sampled token requires no extra decode once context is full.
        let limit = (max_tok as usize).min(ctx.n_ctx() as usize - tokens.len());
        let mut timing = super::phase_metrics::Decode::default();
        for offset in 0..limit {
            if stopped(is_cancelled, Phase::Decode, offset, 0) {
                return Ok((out, FinishReason::Cancelled));
            }
            let tok = sampler.sample(ctx, -1); // also accepts it (#289)
            if self.model.vocab().is_eog(tok) {
                return Ok((out, FinishReason::Stop));
            }
            out.push(tok);
            if offset + 1 == limit {
                return Ok((out, FinishReason::MaxTokens));
            }
            let start = std::time::Instant::now();
            commit(ctx, &mut batch, tok, start_pos + offset as i32, &mut track)?;
            timing.record(start.elapsed());
        }
        Ok((out, FinishReason::MaxTokens))
    }
}

/// Decode one generated token at `pos` and record it as resident KV.
fn commit(
    ctx: &mut LlamaContext<'_>,
    batch: &mut LlamaBatch,
    tok: LlamaToken,
    pos: i32,
    track: &mut Option<&mut Vec<LlamaToken>>,
) -> Result<(), InferenceError> {
    batch.clear();
    add_one(batch, tok, pos)?;
    decode(ctx, batch)?;
    if let Some(t) = track.as_deref_mut() {
        t.push(tok);
    }
    Ok(())
}
