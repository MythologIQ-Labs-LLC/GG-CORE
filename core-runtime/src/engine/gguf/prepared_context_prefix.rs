//! Per-slot prefix KV reuse: the model-free decision (sidecar of
//! `prepared_context.rs`, Section 4 Razor).
//!
//! A prepared slot may keep the KV of its last request instead of clearing
//! it. [`RetainedKv`] records exactly what sequence 0 then holds: its tokens,
//! the decode batches (`(start, len)`) that produced them, the reuse scope
//! of the request that produced them, and the owning model instance.
//!
//! # Equivalence with a cold run
//!
//! llama.cpp CPU numerics depend on how a prompt is split into decode
//! batches (N7, #184), so reuse must reproduce the cold run's batches
//! exactly. The cold split is the deterministic [`prefill_schedule`]: a pure
//! function of position, remaining length, thread bucket, model bytes and
//! cap. A reused prefix of length `L` is therefore accepted only when
//! (a) the retained batches up to `L` are *identical* to the cold plan's
//! first batches for the new prompt (same starts and lengths, so every
//! position was computed by the same batch over the same earlier KV),
//! (b) `L` is a cold-plan boundary, so the suffix continues with the very
//! batches a cold run decodes next, and (c) `L` is below the prompt length,
//! so the final batch (the one whose logits are sampled) is always
//! re-decoded. Single-token generation decodes never match a multi-token
//! cold batch, so generated tokens are reused only when the cold plan
//! itself has a 1-token batch at that position.
//!
//! KV writes precede llama.cpp's output-row selection (`inp_out_ids` only
//! trims the last layer's rows after its K/V store), so which token of a
//! batch produced logits does not change the cached K/V. Cell placement is
//! also identical: `llama_memory_seq_rm` moves the free-cell head back to
//! the first removed cell, so the suffix lands in the cells a cold run uses.
//!
//! [`prefill_schedule`]: super::prefill_schedule

use super::prefill_schedule::{self, MAX_PREFILL_CHUNK};

/// Opaque per-caller reuse key. Only a request carrying the same scope may
/// reuse a slot's KV; `None` on a request means "never reuse, never keep".
pub type ReuseScope = [u8; 32];

/// What sequence 0 of a prepared slot holds after its last request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetainedKv {
    pub scope: ReuseScope,
    /// Owning model instance (`Binding::instance`).
    pub instance: usize,
    /// Token ids at KV positions `0..tokens.len()`.
    pub tokens: Vec<i32>,
    /// Decode batches `(start, len)`, contiguous from 0 to `tokens.len()`.
    pub chunks: Vec<(usize, usize)>,
}

impl RetainedKv {
    /// Internal consistency: batches tile `0..tokens.len()` exactly.
    pub(crate) fn is_consistent(&self) -> bool {
        let mut next = 0usize;
        for &(start, len) in &self.chunks {
            if start != next || len == 0 {
                return false;
            }
            next = start + len;
        }
        next == self.tokens.len()
    }
}

/// What the cold prefill plan depends on besides the prompt length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanInputs {
    pub threads: u32,
    pub model_bytes: u64,
    /// `min(n_batch, n_ubatch)` of the live context.
    pub native_cap: usize,
}

/// The cold run's prefill batches for an `n`-token prompt, exactly as
/// `prefill::decode_prompt` splits it.
pub(crate) fn cold_plan(n: usize, inputs: PlanInputs) -> Vec<(usize, usize)> {
    let cap = MAX_PREFILL_CHUNK.min(inputs.native_cap);
    let mut plan = Vec::new();
    let mut pos = 0;
    while pos < n {
        let len = prefill_schedule::chunk(pos, n - pos, inputs.threads, inputs.model_bytes, cap)
            .clamp(1, n - pos);
        plan.push((pos, len));
        pos += len;
    }
    plan
}

fn common_prefix(a: &[i32], b: &[i32]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Longest provably equivalent reusable prefix (see the module docs), or 0
/// for a full reset: scope or instance mismatch, inconsistent record, or no
/// shared cold-plan boundary below the prompt length.
pub(crate) fn reusable_prefix(
    retained: &RetainedKv,
    scope: &ReuseScope,
    instance: usize,
    prompt: &[i32],
    cold: &[(usize, usize)],
) -> usize {
    if retained.scope != *scope || retained.instance != instance || !retained.is_consistent() {
        return 0;
    }
    let common = common_prefix(&retained.tokens, prompt);
    let mut reuse = 0;
    for (kept, planned) in retained.chunks.iter().zip(cold) {
        let end = planned.0 + planned.1;
        if kept != planned || end > common || end >= prompt.len() {
            break;
        }
        reuse = end;
    }
    reuse
}

#[cfg(test)]
#[path = "prepared_context_prefix_tests.rs"]
mod tests;
