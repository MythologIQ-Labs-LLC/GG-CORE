//! Persistent-KV speculative session on a *leased prepared* context.
//!
//! The library session (`speculative_session.rs`) creates its own context,
//! which a request thread must never do (plan v4 I1) and whose bytes no
//! admission reserved. This session instead runs on a slot leased from a
//! model's prepared pool, so speculation on the serving path allocates
//! nothing beyond the admitted slots. KV discipline is the same: the prompt
//! is prefilled once (on the deterministic N7 schedule, with stop checks),
//! each step decodes only the committed delta, and draft positions are
//! removed after every verify or draft block, verified by position.
//!
//! Sampling: the target replays the request's own sampler chain
//! ([`Replay`]) exactly as the plain decoder drives it, so a draft token is
//! accepted iff the plain decoder would sample it from the same logits. The
//! draft model samples greedily (`Replay` absent).
//!
//! Any error taints the lease (KV no longer matches `kv_len`): it is
//! discarded and refilled instead of returned.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;

use super::backend::LlamaBackendInner;
use super::context_pool::Lease;
use super::prefill::{decode_range, StopCheck};
use super::prepared_context::PreparedContext;
use crate::engine::speculative_types::VerifyResult;
use crate::engine::InferenceError;

/// One KV session over one leased slot.
pub(crate) struct LeasedKv<'p> {
    lease: Lease<'p, PreparedContext>,
    /// Context tokens currently in the KV (positions `0..kv_len`).
    kv_len: usize,
    /// The logits at index `-1` belong to the last of the `kv_len` tokens.
    fresh: bool,
    replay: Option<Replay>,
}

impl<'p> LeasedKv<'p> {
    /// Take a lease; any KV kept for prefix reuse is cleared first.
    pub(crate) fn new(
        mut lease: Lease<'p, PreparedContext>,
        replay: Option<Replay>,
    ) -> Result<Self, InferenceError> {
        if let Err(reason) = lease.get_mut().ensure_clean() {
            lease.taint();
            return Err(InferenceError::ModelError(format!(
                "speculative slot could not be cleared: {reason}"
            )));
        }
        Ok(Self {
            lease,
            kv_len: 0,
            fresh: false,
            replay,
        })
    }

    fn run<R>(
        &mut self,
        f: impl FnOnce(&LlamaBackendInner, &mut LlamaContext<'_>) -> Result<R, InferenceError>,
    ) -> Result<R, InferenceError> {
        let out = self.lease.get_mut().with(f);
        if out.is_err() {
            self.lease.taint();
        }
        out
    }

    /// Prefill the whole prompt on the plain decoder's N7 schedule, polling
    /// `stop` before every chunk, so the KV and the first logits match the
    /// plain decoder's split exactly (greedy output depends on the decode
    /// split). `Ok(false)`: stopped (the lease is reset on drop).
    pub(crate) fn prime(
        &mut self,
        prompt: &[u32],
        stop: StopCheck<'_>,
    ) -> Result<bool, InferenceError> {
        if prompt.is_empty() {
            return Err(InferenceError::InputValidation(
                "prompt must contain at least one token".into(),
            ));
        }
        let toks = to_llama(prompt);
        let done = self.run(|inner, ctx| inner.prefill(ctx, &toks, stop))?;
        if done {
            self.kv_len = prompt.len();
            self.fresh = true;
        }
        Ok(done)
    }

    /// Bring the KV to exactly `context` with fresh logits at index `-1`:
    /// keep them when already fresh, else reuse `[0, p-1)`, trim or extend
    /// it, then re-decode the last token.
    fn seat(&mut self, toks: &[LlamaToken]) -> Result<(), InferenceError> {
        let Some(head) = toks.len().checked_sub(1) else {
            return Err(InferenceError::InputValidation(
                "speculative context must be non-empty".into(),
            ));
        };
        let kv = self.kv_len;
        if self.fresh && kv == toks.len() {
            return Ok(());
        }
        self.fresh = false;
        self.run(|_inner, ctx| {
            if kv > head {
                rollback(ctx, head)?;
            } else if kv < head {
                decode_range(ctx, &toks[kv..head], position(kv)?, false)?;
            }
            decode_range(ctx, &toks[head..], position(head)?, false)
        })?;
        self.kv_len = toks.len();
        self.fresh = true;
        Ok(())
    }

    /// Verify `draft` after `context` with the session's sampler, then
    /// remove the draft positions so the KV holds exactly `context`.
    pub(crate) fn verify(
        &mut self,
        context: &[u32],
        draft: &[u32],
    ) -> Result<VerifyResult, InferenceError> {
        if draft.is_empty() {
            return Ok(VerifyResult::accept_all(0));
        }
        let ctx_toks = to_llama(context);
        self.seat(&ctx_toks)?;
        let base = context.len();
        let draft_toks = to_llama(draft);
        let replay = self.replay.clone();
        let outcome = self.run(|inner, ctx| {
            let mut s = match &replay {
                Some(r) => r.chain(inner, &ctx_toks),
                None => LlamaSampler::greedy(),
            };
            // draft[0] is predicted by the seated tail logit, read first.
            let first = next(&mut s, ctx, -1);
            decode_range(ctx, &draft_toks, position(base)?, true)?;
            Ok(compare(&mut s, ctx, first, draft))
        })?;
        self.fresh = false;
        self.run(|_inner, ctx| rollback(ctx, base))?;
        self.kv_len = base;
        Ok(outcome)
    }

    /// The next token after `context` (not committed).
    pub(crate) fn generate_one(&mut self, context: &[u32]) -> Result<u32, InferenceError> {
        let toks = to_llama(context);
        self.seat(&toks)?;
        let lease = &mut self.lease;
        let replay = self.replay.as_ref();
        let out = lease.get_mut().with(|inner, ctx| {
            let mut s = match replay {
                Some(r) => r.chain(inner, &toks),
                None => LlamaSampler::greedy(),
            };
            next(&mut s, ctx, -1)
        });
        Ok(out.0 as u32)
    }

    /// Up to `max` draft tokens after `context` (stopping before an
    /// end-of-generation token); the drafted positions are removed again.
    pub(crate) fn draft_block(
        &mut self,
        context: &[u32],
        max: usize,
    ) -> Result<Vec<u32>, InferenceError> {
        let toks = to_llama(context);
        self.seat(&toks)?;
        let base = context.len();
        self.fresh = false;
        let out = self.run(|inner, ctx| {
            let room = (ctx.n_ctx() as usize).saturating_sub(base + 1);
            let drafted = greedy_run(inner, ctx, base, max.min(room))?;
            rollback(ctx, base)?;
            Ok(drafted)
        })?;
        self.kv_len = base;
        Ok(out)
    }
}

#[path = "speculative_lease_ops.rs"]
mod ops;
pub(crate) use ops::Replay;
use ops::{compare, greedy_run, next, position, rollback, to_llama};

#[cfg(test)]
#[path = "speculative_lease_real_tests.rs"]
mod real_tests;
