//! Free helpers of the leased speculative session (sidecar of
//! `speculative_lease.rs`, Section 4 Razor): sampler replay, draft
//! comparison, greedy drafting and verified KV rollback.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;

use super::super::backend::{add_one, build_sampler, decode, LlamaBackendInner};
use crate::engine::speculative_types::VerifyResult;
use crate::engine::{InferenceConfig, InferenceError};

/// The request's sampler chain and where its prompt ends.
#[derive(Clone)]
pub(crate) struct Replay {
    pub config: InferenceConfig,
    pub prompt_len: usize,
}

impl Replay {
    /// The chain in the state the plain decoder has before sampling the
    /// token after `context`: `accept_many(prompt)`, then every generated
    /// token accepted twice (`sample` accepts, then an explicit `accept`).
    pub(super) fn chain(&self, inner: &LlamaBackendInner, context: &[LlamaToken]) -> LlamaSampler {
        let mut s = build_sampler(&self.config, inner.model.n_vocab());
        let split = self.prompt_len.min(context.len());
        s.accept_many(context[..split].iter().copied());
        for &t in &context[split..] {
            s.accept(t);
            s.accept(t);
        }
        s
    }
}

/// Sample at `idx` and accept the result again, as the plain decoder does.
pub(super) fn next(s: &mut LlamaSampler, ctx: &LlamaContext<'_>, idx: i32) -> LlamaToken {
    let tok = s.sample(ctx, idx);
    s.accept(tok);
    tok
}

/// First divergence of `draft` from the sampler; `first` was sampled from
/// the tail logit, draft token `i >= 1` is predicted by batch logit `i-1`.
pub(super) fn compare(
    s: &mut LlamaSampler,
    ctx: &LlamaContext<'_>,
    first: LlamaToken,
    draft: &[u32],
) -> VerifyResult {
    if first.0 as u32 != draft[0] {
        return VerifyResult::diverge_at(0, first.0 as u32);
    }
    for (i, &want) in draft.iter().enumerate().skip(1) {
        let got = next(s, ctx, (i - 1) as i32).0 as u32;
        if got != want {
            return VerifyResult::diverge_at(i, got);
        }
    }
    VerifyResult::accept_all(draft.len())
}

/// Sample and decode up to `limit` greedy tokens from position `base`.
pub(super) fn greedy_run(
    inner: &LlamaBackendInner,
    ctx: &mut LlamaContext<'_>,
    base: usize,
    limit: usize,
) -> Result<Vec<u32>, InferenceError> {
    let mut greedy = LlamaSampler::greedy();
    let mut batch = LlamaBatch::new(1, 1);
    let mut out = Vec::with_capacity(limit);
    for i in 0..limit {
        let tok = greedy.sample(ctx, -1);
        if inner.model.vocab().is_eog(tok) {
            break;
        }
        out.push(tok.0 as u32);
        if i + 1 == limit {
            break;
        }
        batch.clear();
        add_one(&mut batch, tok, position(base + i)?)?;
        decode(ctx, &mut batch)?;
    }
    Ok(out)
}

/// Remove KV positions `[keep, ∞)` of sequence 0 and verify the result.
pub(super) fn rollback(ctx: &mut LlamaContext<'_>, keep: usize) -> Result<(), InferenceError> {
    let p0 = u32::try_from(keep)
        .map_err(|_| InferenceError::InputValidation("KV position exceeds u32".into()))?;
    ctx.kv_cache_seq_rm(0, Some(p0), None)
        .map_err(|e| InferenceError::ModelError(format!("decode: kv rollback: {e}")))?;
    if ctx.kv_cache_seq_pos_max(0) != position(keep)? - 1 {
        return Err(InferenceError::ModelError(
            "decode: kv rollback left unexpected positions".into(),
        ));
    }
    Ok(())
}

pub(super) fn position(p: usize) -> Result<i32, InferenceError> {
    i32::try_from(p)
        .map_err(|_| InferenceError::InputValidation("decode position exceeds i32".into()))
}

pub(super) fn to_llama(tokens: &[u32]) -> Vec<LlamaToken> {
    tokens.iter().map(|&t| LlamaToken(t as i32)).collect()
}
