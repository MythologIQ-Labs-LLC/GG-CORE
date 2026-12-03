//! Native unary constrained decoding on an existing prepared GGUF context.
//!
//! Backend-only: the caller owns ingress, model admission and egress. No
//! arbitrary grammar text, speculative path, new context or streaming output.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::{data_array::LlamaTokenDataArray, LlamaToken};

use super::backend::{add_one, build_sampler, decode, ensure_prompt_room, LlamaBackendInner};
use super::prefill::StopCheck;
use super::stop_observe::{stopped, Phase};
use crate::engine::structured::{StructuredContract, MAX_OUTPUT_BYTES};
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError};

const MAX_STRUCTURED_TOKENS: u32 = 4096;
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
        sampling.accept_many(prompt.iter().copied());
        Ok(Self { grammar, sampling })
    }

    fn next(&mut self, ctx: &LlamaContext<'_>) -> Result<LlamaToken, InferenceError> {
        let mut candidates = ctx.token_data_array_ith(-1);
        self.grammar.apply(&mut candidates);
        // Avoid native sampling of an all-masked or nonfinite distribution.
        // Rebuild the array so selected/sorted metadata from the grammar
        // pass cannot influence the ordinary sampling chain.
        candidates
            .data
            .retain(|candidate| candidate.logit().is_finite());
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
        self.grammar.accept(token);
        self.sampling.accept(token);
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
        let limit =
            (config.max_tokens.unwrap_or(0) as usize).min(ctx.n_ctx() as usize - tokens.len());
        let bytes = self.decode_structured(ctx, tokens.len(), limit, &mut samplers, stop)?;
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
        })
    }

    fn decode_structured(
        &self,
        ctx: &mut LlamaContext<'_>,
        start: usize,
        limit: usize,
        samplers: &mut Samplers,
        stop: StopCheck<'_>,
    ) -> Result<(Vec<u8>, usize), InferenceError> {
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
            let piece = vocab.token_to_piece(token, false, None);
            if piece.len() > MAX_OUTPUT_BYTES - bytes.len() {
                return Err(incomplete());
            }
            bytes.extend_from_slice(&piece);
            if offset + 1 == limit {
                break;
            }
            batch.clear();
            add_one(&mut batch, token, (start + offset) as i32)?;
            decode(ctx, &mut batch)?;
        }
        // Even a syntactically valid prefix is not a completed native result
        // if generation stopped on its token/context budget rather than EOG.
        Err(incomplete())
    }
}
