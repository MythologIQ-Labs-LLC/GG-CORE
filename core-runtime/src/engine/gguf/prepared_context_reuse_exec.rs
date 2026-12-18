//! Scoped prefill and generation on a leased slot (sidecar of
//! `prepared_context_reuse.rs`, Section 4 Razor): seat the reusable
//! prefix, decode the rest on the cold N7 plan, and record what the KV
//! holds afterwards.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::token::LlamaToken;

use super::super::backend::{decode, ensure_prompt_room, LlamaBackendInner};
use super::super::prefill::StopCheck;
use super::super::prepared_context_prefix::{cold_plan, reusable_prefix, PlanInputs, RetainedKv};
use super::super::stop_observe::{stopped, Phase};
use super::ReuseSlot;
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError, StreamUsage};
use crate::security::stream_sanitizer::StreamSanitizer;

type Plan = Vec<(usize, usize)>;

impl LlamaBackendInner {
    pub(super) fn generate_reusing(
        &self,
        ctx: &mut LlamaContext<'_>,
        prompt: &str,
        config: &InferenceConfig,
        stop: StopCheck<'_>,
        mut slot: ReuseSlot<'_>,
    ) -> Result<GenerationResult, InferenceError> {
        let tokens = self.tokenize(prompt)?;
        ensure_prompt_room(ctx, tokens.len())?;
        let Some(plan) = self.prefill_reusing(ctx, &tokens, stop, &mut slot)? else {
            return self.generation_result(&[], FinishReason::Cancelled, tokens.len());
        };
        let max_tok = config.max_tokens.unwrap_or(256);
        let mut decoded = Vec::new();
        let (out, reason) =
            self.decode_loop(ctx, &tokens, max_tok, config, stop, Some(&mut decoded))?;
        *slot.kept = Some(record(&slot, &tokens, plan, &decoded));
        self.generation_result(&out, reason, tokens.len())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stream_reusing(
        &self,
        ctx: &mut LlamaContext<'_>,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        stop: StopCheck<'_>,
        sanitizer: Option<&mut StreamSanitizer>,
        mut slot: ReuseSlot<'_>,
    ) -> Result<StreamUsage, InferenceError> {
        let tokens = self.tokenize(prompt)?;
        ensure_prompt_room(ctx, tokens.len())?;
        let Some(plan) = self.prefill_reusing(ctx, &tokens, stop, &mut slot)? else {
            return Ok(StreamUsage::default());
        };
        let mut decoded = Vec::new();
        let result = self.stream_loop(
            ctx,
            &tokens,
            config,
            sender,
            stop,
            sanitizer,
            Some(&mut decoded),
        );
        if result.is_ok() {
            *slot.kept = Some(record(&slot, &tokens, plan, &decoded));
        }
        result
    }

    /// Seat the longest reusable prefix, then prefill the rest on the cold
    /// plan. Returns the full plan, or `None` when stopped mid-prefill (the
    /// record stays empty, so the lease drop clears the partial KV).
    fn prefill_reusing(
        &self,
        ctx: &mut LlamaContext<'_>,
        tokens: &[LlamaToken],
        stop: StopCheck<'_>,
        slot: &mut ReuseSlot<'_>,
    ) -> Result<Option<Plan>, InferenceError> {
        let ids: Vec<i32> = tokens.iter().map(|t| t.0).collect();
        let shape = self.prefill_shape();
        let inputs = PlanInputs {
            threads: shape.threads,
            model_bytes: shape.model_bytes,
            native_cap: ctx.n_batch().min(ctx.n_ubatch()) as usize,
        };
        let plan = cold_plan(tokens.len(), inputs);
        let candidate = slot.kept.take().map_or(0, |kept| {
            reusable_prefix(&kept, &slot.scope, slot.instance, &ids, &plan)
        });
        let reused = seat_prefix(ctx, candidate)?;
        #[cfg(test)]
        super::test_probe::set_reused(reused);
        let start = std::time::Instant::now();
        if !decode_planned(ctx, tokens, &plan, reused, stop)? {
            return Ok(None);
        }
        super::super::phase_metrics::prefilled(ctx, start.elapsed(), tokens.len(), reused);
        Ok(Some(plan))
    }
}

/// Keep KV positions `0..reuse` and drop the rest, verifying the result;
/// on any doubt clear everything. Returns the prefix actually kept.
fn seat_prefix(ctx: &mut LlamaContext<'_>, reuse: usize) -> Result<usize, InferenceError> {
    if let (Ok(keep), Ok(last)) = (u32::try_from(reuse), i32::try_from(reuse)) {
        if reuse > 0
            && ctx.kv_cache_seq_rm(0, Some(keep), None).is_ok()
            && seq0(ctx) == (0, last - 1)
        {
            return Ok(reuse);
        }
    }
    if seq0(ctx) != (-1, -1) {
        ctx.clear_kv_cache();
    }
    if seq0(ctx) != (-1, -1) {
        // `decode:` marks native state as unknown: the lease is discarded.
        return Err(InferenceError::ModelError(
            "decode: KV not empty after prefix-reuse reset".into(),
        ));
    }
    Ok(0)
}

/// KV positions of sequence 0, `(-1, -1)` when empty.
fn seq0(ctx: &LlamaContext<'_>) -> (i32, i32) {
    (ctx.kv_cache_seq_pos_min(0), ctx.kv_cache_seq_pos_max(0))
}

/// Decode the plan's batches from `from` on, exactly as the cold prefill
/// does (`prefill::decode_chunked`): a stop check before every batch, and
/// logits only for the prompt's final token. `Ok(false)`: stopped.
fn decode_planned(
    ctx: &mut LlamaContext<'_>,
    tokens: &[LlamaToken],
    plan: &[(usize, usize)],
    from: usize,
    stop: StopCheck<'_>,
) -> Result<bool, InferenceError> {
    for &(start, len) in plan.iter().filter(|c| c.0 >= from) {
        if stopped(stop, Phase::Prefill, start, tokens.len() - start) {
            return Ok(false);
        }
        let last = start + len == tokens.len();
        let mut batch = LlamaBatch::new(len, 1);
        for (i, &tok) in tokens[start..start + len].iter().enumerate() {
            let pos = i32::try_from(start + i).map_err(|_| {
                InferenceError::InputValidation("decode position exceeds i32".into())
            })?;
            batch
                .add(tok, pos, &[0], last && i + 1 == len)
                .map_err(|e| InferenceError::ModelError(format!("batch: {e}")))?;
        }
        decode(ctx, &mut batch)?;
    }
    Ok(true)
}

/// The record of what the KV holds: prompt batches then one single-token
/// batch per decoded generated token.
fn record(
    slot: &ReuseSlot<'_>,
    tokens: &[LlamaToken],
    mut plan: Plan,
    decoded: &[LlamaToken],
) -> RetainedKv {
    let mut ids: Vec<i32> = tokens.iter().map(|t| t.0).collect();
    for (i, tok) in decoded.iter().enumerate() {
        plan.push((tokens.len() + i, 1));
        ids.push(tok.0);
    }
    RetainedKv {
        scope: slot.scope,
        instance: slot.instance,
        tokens: ids,
        chunks: plan,
    }
}
