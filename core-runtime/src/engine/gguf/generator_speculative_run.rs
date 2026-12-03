//! Draft-model speculative decoding on the serving path (operator opt-in,
//! `GG_CORE_SPECULATIVE=draft:<model_id>`).
//!
//! Both models run on slots leased from their own prepared pools, so
//! speculation allocates nothing beyond admitted memory and never creates a
//! context on a request thread. The target lease waits like any request
//! (cancel-aware); the draft lease is taken only if a slot is free *now*
//! (never waiting for a second model while holding the first). Every
//! ineligible case returns `Ok(None)` and the caller runs the plain path:
//! non-deterministic sampling (temperature above 0), mismatched
//! vocabularies, a request that might not fit both context windows, or no
//! free draft slot.
//!
//! Output contract: the target replays the request's own sampler chain
//! (repetition penalty included) for every token, so a draft token is
//! committed iff the plain decoder would sample it from the same logits.
//! llama.cpp CPU logits depend on batch composition (N7), and verification
//! batches differ from the plain decoder's single-token decodes, so equality
//! with the plain path is expected but not bitwise guaranteed at near-tied
//! logits (evidence pending).

use llama_cpp_2::token::LlamaToken;

use super::backend::LlamaBackendInner;
use super::context_pool::Lease;
use super::generator::GgufGenerator;
use super::generator_pool::MAX_LEASE_WAIT;
use super::prefill::StopCheck;
use super::prepared_context::PreparedContext;
use super::speculative_lease::{LeasedKv, Replay};
use super::speculative_lease_adapters::{LeasedDraft, LeasedTarget};
use crate::engine::adaptive_speculative::executor::AdaptiveSpeculativeExecutor;
use crate::engine::adaptive_speculative::heuristic::{
    AdaptiveVerificationScheduler, HeuristicConfidenceEstimator,
};
use crate::engine::adaptive_speculative::telemetry::SpeculativeTelemetry;
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError};
use crate::models::speculative_config::AdaptiveSpeculativeConfig;

/// Operator speculation settings for one request.
#[derive(Clone, Copy)]
pub struct SpeculativeRun<'a> {
    pub config: &'a AdaptiveSpeculativeConfig,
    pub telemetry: &'a SpeculativeTelemetry,
}

/// Deterministic sampling: at temperature 0 llama.cpp's `temp` sampler keeps
/// only the arg-max of the (penalized, top-k/top-p filtered) logits, so the
/// chain's choice depends on the logits and accepted history alone and a
/// replay reproduces it. Above 0 the `dist` draw makes verification unsound.
pub(crate) fn deterministic_sampling(config: &InferenceConfig) -> bool {
    config.temperature <= 0.0
}

/// The whole request (prompt, every output token, one draft block and its
/// seated token) fits a context of `n_ctx`, so the plain decoder's limit
/// `min(max, n_ctx - prompt)` equals `max` and no verify can overflow.
pub(crate) fn fits_context(n_ctx: u32, prompt: usize, max: usize, max_draft: usize) -> bool {
    prompt >= 1
        && prompt
            .checked_add(max)
            .and_then(|n| n.checked_add(max_draft))
            .and_then(|n| n.checked_add(1))
            .is_some_and(|n| n < n_ctx as usize)
}

fn cancelled() -> GenerationResult {
    GenerationResult {
        text: String::new(),
        tokens_generated: 0,
        finish_reason: FinishReason::Cancelled,
        prompt_tokens: None,
    }
}

impl GgufGenerator {
    /// Speculative unary generation with `draft`. `Ok(None)`: not eligible
    /// or no free draft slot; run the plain path instead.
    pub async fn speculative_unary(
        &self,
        draft: &GgufGenerator,
        prompt: &str,
        config: &InferenceConfig,
        run: SpeculativeRun<'_>,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<Option<GenerationResult>, InferenceError> {
        let Some((target, ids)) = self.eligible_for(draft, prompt, config, run.config)? else {
            return Ok(None);
        };
        let Some(target_lease) = self.lease_bound(stop, MAX_LEASE_WAIT, None)? else {
            return Ok(Some(cancelled()));
        };
        // Never wait for the second model while holding the first.
        let Some(draft_lease) = draft.try_lease_now() else {
            return Ok(None);
        };
        let replay = Replay {
            config: config.clone(),
            prompt_len: ids.len(),
        };
        let mut target_kv = LeasedKv::new(target_lease, Some(replay))?;
        if !target_kv.prime(&ids, stop)? {
            return Ok(Some(cancelled()));
        }
        let verifier = LeasedTarget::new(target_kv, target);
        let drafter = LeasedDraft::new(prime_draft(draft_lease, &ids, stop));
        let (out, reason) = execute(&drafter, &verifier, config, run, &ids, stop).await?;
        target.generation_result(&out, reason, ids.len()).map(Some)
    }

    /// The target backend and prompt ids when this request may speculate.
    fn eligible_for<'a>(
        &'a self,
        draft: &GgufGenerator,
        prompt: &str,
        config: &InferenceConfig,
        spec: &AdaptiveSpeculativeConfig,
    ) -> Result<Option<(&'a LlamaBackendInner, Vec<u32>)>, InferenceError> {
        let (Some(target), Some(drafter)) = (self.inner.as_deref(), draft.inner.as_deref()) else {
            return Ok(None);
        };
        let ids: Vec<u32> = target
            .tokenize(prompt)?
            .iter()
            .map(|t| t.0 as u32)
            .collect();
        let max = config.max_tokens.unwrap_or(256) as usize;
        let fits = |n_ctx| fits_context(n_ctx, ids.len(), max, spec.max_draft_tokens);
        let eligible = deterministic_sampling(config)
            && target.model.n_vocab() == drafter.model.n_vocab()
            && fits(target.shape.n_ctx)
            && fits(drafter.shape.n_ctx);
        Ok(eligible.then_some((target, ids)))
    }
}

/// Prime the draft slot; any failure or stop leaves the drafter quiet.
fn prime_draft<'p>(
    lease: Lease<'p, PreparedContext>,
    ids: &[u32],
    stop: StopCheck<'_>,
) -> Option<LeasedKv<'p>> {
    let mut kv = LeasedKv::new(lease, None).ok()?;
    matches!(kv.prime(ids, stop), Ok(true)).then_some(kv)
}

/// Run the adaptive executor over the leased sessions.
async fn execute(
    drafter: &LeasedDraft<'_>,
    verifier: &LeasedTarget<'_>,
    config: &InferenceConfig,
    run: SpeculativeRun<'_>,
    ids: &[u32],
    stop: StopCheck<'_>,
) -> Result<(Vec<LlamaToken>, FinishReason), InferenceError> {
    let max = config.max_tokens.unwrap_or(256) as usize;
    let estimator =
        HeuristicConfidenceEstimator::new(config.temperature, config.repetition_penalty);
    let scheduler = AdaptiveVerificationScheduler::new(run.config.clone());
    let exec = AdaptiveSpeculativeExecutor::new(
        drafter,
        verifier,
        &estimator,
        &scheduler,
        run.telemetry,
        run.config.max_draft_tokens,
    );
    let (out, reason) = exec.run_controlled(ids, max, stop).await?;
    Ok((out.iter().map(|&t| LlamaToken(t as i32)).collect(), reason))
}

#[cfg(test)]
#[path = "generator_speculative_run_tests.rs"]
mod tests;
