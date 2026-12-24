//! Native unary constrained decoding on an existing prepared GGUF context.
//!
//! Backend-only: the caller owns ingress, model admission and egress. No
//! arbitrary grammar text, speculative path, new context or streaming output.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::{data_array::LlamaTokenDataArray, LlamaToken};
use llama_cpp_2::vocab::LlamaVocab;

use super::backend::{add_one, build_sampler, decode, ensure_prompt_room, LlamaBackendInner};
use super::prefill::StopCheck;
use super::stop_observe::{stopped, Phase};
use crate::engine::structured::{
    StructuredContract, MAX_OUTPUT_BYTES, MAX_STRUCTURED_OUTPUT_TOKENS,
};
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError};

const MAX_STRUCTURED_TOKENS: u32 = MAX_STRUCTURED_OUTPUT_TOKENS as u32;
const MAX_VOCAB: i32 = 262_144;

pub(super) fn incomplete() -> InferenceError {
    InferenceError::OutputFiltered {
        reason: "structured generation did not complete".into(),
    }
}

pub(super) fn validate_config(config: &InferenceConfig) -> Result<(), InferenceError> {
    config.validate()?;
    if !matches!(config.max_tokens, Some(1..=MAX_STRUCTURED_TOKENS))
        || config.top_k > i32::MAX as u32
    {
        return Err(InferenceError::InputValidation(
            "structured generation requires 1..=4096 max_tokens and bounded top_k".into(),
        ));
    }
    Ok(())
}

struct Samplers {
    grammar: LlamaSampler,
    sampling: LlamaSampler,
    /// Indexed by token id: control tokens that are not end-of-generation.
    /// llama.cpp's grammar matches each candidate's special-rendered text, so
    /// a control token such as `<|im_start|>` could otherwise be accepted
    /// inside a JSON string. Masking them keeps every grammar-checked byte
    /// identical to an emitted byte and keeps template markers out of data.
    blocked: Vec<bool>,
}

/// One pass over the vocabulary per request (at most `MAX_VOCAB` lookups).
fn blocked_tokens(backend: &LlamaBackendInner, n_vocab: i32) -> Vec<bool> {
    let vocab = backend.model.vocab();
    (0..n_vocab)
        .map(|id| {
            let token = LlamaToken::new(id);
            vocab.is_control(token) && !vocab.is_eog(token)
        })
        .collect()
}

/// Out-of-range ids are treated as blocked (fail closed).
fn is_blocked(blocked: &[bool], token: LlamaToken) -> bool {
    usize::try_from(token.0)
        .ok()
        .and_then(|index| blocked.get(index).copied())
        .unwrap_or(true)
}

fn accept(sampler: &mut LlamaSampler, token: LlamaToken) -> Result<(), InferenceError> {
    // try_accept surfaces a native grammar/sampler exception as an error
    // instead of discarding it, so a rejected token fails the request closed.
    sampler.try_accept(token).map_err(|_| incomplete())
}

impl Samplers {
    fn new(
        backend: &LlamaBackendInner,
        contract: &StructuredContract,
        config: &InferenceConfig,
        prompt: &[LlamaToken],
    ) -> Result<Self, InferenceError> {
        let vocab = backend.model.n_vocab();
        if !(1..=MAX_VOCAB).contains(&vocab) {
            return Err(InferenceError::CapabilityNotSupported(
                "structured generation vocabulary exceeds supported bounds".into(),
            ));
        }
        let grammar =
            LlamaSampler::grammar(&backend.model, contract.gbnf(), "root").map_err(|_| {
                InferenceError::ModelError("native grammar initialization failed".into())
            })?;
        let mut sampling = build_sampler(config, vocab);
        // Only the regular sampler sees prompt tokens. The grammar starts
        // at the root of the generated document, never the rendered prompt.
        for token in prompt {
            accept(&mut sampling, *token)?;
        }
        let blocked = blocked_tokens(backend, vocab);
        Ok(Self {
            grammar,
            sampling,
            blocked,
        })
    }

    /// Append exactly the bytes the grammar matched (special = true).
    fn render(
        &self,
        vocab: &LlamaVocab<'_>,
        token: LlamaToken,
        bytes: &mut Vec<u8>,
    ) -> Result<(), InferenceError> {
        if is_blocked(&self.blocked, token) {
            return Err(incomplete()); // unreachable: masked before sampling
        }
        let piece = vocab.token_to_piece(token, true, None);
        if piece.len() > MAX_OUTPUT_BYTES - bytes.len() {
            return Err(incomplete());
        }
        bytes.extend_from_slice(&piece);
        Ok(())
    }

    fn next(&mut self, ctx: &LlamaContext<'_>) -> Result<LlamaToken, InferenceError> {
        let mut candidates = ctx.token_data_array_ith(-1);
        self.grammar.apply(&mut candidates);
        // Avoid native sampling of an all-masked or nonfinite distribution,
        // and never offer a non-EOG control token (see `blocked`). Rebuild the
        // array so selected/sorted metadata from the grammar pass cannot
        // influence the ordinary sampling chain.
        let blocked = &self.blocked;
        candidates.data.retain(|candidate| {
            candidate.logit().is_finite() && !is_blocked(blocked, candidate.id())
        });
        if candidates.data.is_empty() {
            return Err(incomplete());
        }
        let mut allowed = LlamaTokenDataArray::new(candidates.data, false);
        self.sampling.apply(&mut allowed);
        let token = allowed.selected_token().ok_or_else(incomplete)?;
        if !allowed
            .data
            .iter()
            .any(|c| c.id() == token && c.logit().is_finite())
        {
            return Err(incomplete());
        }
        // apply() does not accept; advance each sampler exactly once.
        accept(&mut self.grammar, token)?;
        accept(&mut self.sampling, token)?;
        Ok(token)
    }
}

impl LlamaBackendInner {
    pub(super) fn generate_structured_in(
        &self,
        ctx: &mut LlamaContext<'_>,
        prompt: &str,
        config: &InferenceConfig,
        contract: &StructuredContract,
        stop: StopCheck<'_>,
    ) -> Result<GenerationResult, InferenceError> {
        let tokens = self.tokenize(prompt)?;
        ensure_prompt_room(ctx, tokens.len())?;
        let mut samplers = Samplers::new(self, contract, config, &tokens)?;
        if !self.prefill(ctx, &tokens, stop)? {
            return Err(incomplete());
        }
        let requested = config.max_tokens.unwrap_or(0) as usize;
        let bytes = self.decode_structured(ctx, tokens.len(), requested, &mut samplers, stop)?;
        if stopped(stop, Phase::Decode, bytes.1, 0) {
            return Err(incomplete());
        }
        let text = String::from_utf8(bytes.0).map_err(|_| incomplete())?;
        contract
            .validate_output(text.as_bytes())
            .map_err(|_| incomplete())?;
        if stopped(stop, Phase::Decode, bytes.1, 0) {
            return Err(incomplete());
        }
        Ok(GenerationResult {
            text,
            tokens_generated: bytes.1 as u32,
            finish_reason: FinishReason::Stop,
            prompt_tokens: u32::try_from(tokens.len()).ok(),
        })
    }

    fn decode_structured(
        &self,
        ctx: &mut LlamaContext<'_>,
        start: usize,
        requested: usize,
        samplers: &mut Samplers,
        stop: StopCheck<'_>,
    ) -> Result<(Vec<u8>, usize), InferenceError> {
        let room = (ctx.n_ctx() as usize).saturating_sub(start);
        let limit = requested.min(room);
        let mut bytes = Vec::new();
        let mut batch = LlamaBatch::new(1, 1);
        let vocab = self.model.vocab();
        for offset in 0..limit {
            if stopped(stop, Phase::Decode, offset, 0) {
                return Err(incomplete());
            }
            let token = samplers.next(ctx)?;
            if stopped(stop, Phase::Decode, offset, 0) {
                return Err(incomplete());
            }
            if vocab.is_eog(token) {
                return Ok((bytes, offset));
            }
            samplers.render(&vocab, token, &mut bytes)?;
            if offset + 1 == limit {
                break;
            }
            batch.clear();
            add_one(&mut batch, token, (start + offset) as i32)?;
            decode(ctx, &mut batch)?;
        }
        // Even a syntactically valid prefix is not a completed native result
        // if generation stopped on its token/context budget rather than EOG.
        if stopped(stop, Phase::Decode, limit, 0) {
            return Err(incomplete());
        }
        Err(budget_refusal(requested, room))
    }
}

fn budget_refusal(requested: usize, room: usize) -> InferenceError {
    // A tie cannot distinguish the configured budget from context exhaustion.
    if requested > 0 && requested < room {
        return InferenceError::OutputFiltered {
            reason: crate::engine::structured::TOKEN_LIMIT.into(),
        };
    }
    incomplete()
}

#[cfg(test)]
#[path = "execute_structured_tests.rs"]
mod tests;
