//! Adaptive speculative decode wiring for `InferenceEngine` (B-21c).
//!
//! Child module of `engine::inference` so it can reach `InferenceEngine`'s private
//! speculative fields; relocated here to keep `inference.rs` under the Section-4
//! Razor file limit. This library path is entered only from `run` (which
//! `Runtime::infer` wraps with prompt-injection scan + PII sanitize), is off by
//! default, and falls through to single-model on any miss. Rejected draft suffixes
//! are never committed (enforced by the executor). The operator path for the
//! scheduler worker (`run_controlled`, leased prepared slots) lives in
//! `inference_speculative_controlled.rs`.

#[cfg(all(feature = "gguf", feature = "advanced"))]
use std::sync::Arc;

#[cfg(all(feature = "gguf", feature = "advanced"))]
use super::{InferenceError, InferenceParams, InferenceResult};
use crate::engine::InferenceEngine;
#[cfg(all(feature = "gguf", feature = "advanced"))]
use crate::engine::Model;

impl InferenceEngine {
    /// Enable/configure adaptive speculative decoding (B-21c). Off by default; the
    /// speculative path runs only when the config is active AND a draft pair is
    /// registered — otherwise inference falls through to single-model.
    pub fn set_speculative_config(
        &mut self,
        config: crate::models::speculative_config::AdaptiveSpeculativeConfig,
    ) {
        self.spec_config = config;
    }

    /// Register a target -> draft model pair for speculative decoding (B-21c).
    /// Both ids must be registered models; the draft is the smaller model.
    pub async fn register_draft_pair(&self, target_id: String, draft_id: String) {
        self.draft_pairs.write().await.insert(target_id, draft_id);
    }

    /// Snapshot of live speculative telemetry (for `status`).
    pub fn speculative_snapshot(
        &self,
    ) -> crate::engine::adaptive_speculative::telemetry::SpeculativeSessionStats {
        self.spec_telemetry.snapshot()
    }

    /// Attempt an adaptive speculative decode. Returns `None` (fall through to
    /// single-model) unless speculation is active and the target downcasts to a GGUF
    /// generator. A registered draft pair uses the model-based draft; otherwise the
    /// model-free prompt-lookup draft runs against the same target (B-21f).
    #[cfg(all(feature = "gguf", feature = "advanced"))]
    pub(super) async fn try_speculative(
        &self,
        target_id: &str,
        target_model: &Arc<dyn Model>,
        prompt: &str,
        params: &InferenceParams,
    ) -> Option<Result<InferenceResult, InferenceError>> {
        use crate::engine::gguf::GgufGenerator;

        if !self.spec_config.is_active() {
            return None;
        }
        let target_gen = target_model.as_any().downcast_ref::<GgufGenerator>()?;
        let draft_model = match self.draft_pairs.read().await.get(target_id).cloned() {
            Some(draft_id) => self.try_admit_draft(&draft_id).await,
            None => None,
        };
        Some(
            self.run_speculative(target_gen, draft_model.as_ref(), prompt, params)
                .await,
        )
    }

    /// The speculative decode itself: builds the verifier + drafter and runs the
    /// executor. KV reuse lives in the session-backed verifier; the drafter is the
    /// model pair when one resolves, else the model-free prompt-lookup (B-21f).
    #[cfg(all(feature = "gguf", feature = "advanced"))]
    async fn run_speculative(
        &self,
        target_gen: &crate::engine::gguf::GgufGenerator,
        draft_model: Option<&Arc<dyn Model>>,
        prompt: &str,
        params: &InferenceParams,
    ) -> Result<InferenceResult, InferenceError> {
        use crate::engine::adaptive_speculative::executor::AdaptiveSpeculativeExecutor;
        use crate::engine::adaptive_speculative::heuristic::{
            AdaptiveVerificationScheduler, HeuristicConfidenceEstimator,
        };
        use crate::engine::adaptive_speculative::prompt_lookup::PromptLookupDraft;
        use crate::engine::adaptive_speculative::BlockDraftModel;
        use crate::engine::gguf::{GgufBlockDraftModel, GgufGenerator, GgufTargetVerifier};

        let cfg = params.to_config();
        let prompt_tokens = target_gen
            .tokenize(prompt)
            .map_err(|e| InferenceError::ExecutionFailed(e.to_string()))?;
        let verifier = GgufTargetVerifier::new(target_gen);
        // Drafter: model-pair when the draft downcasts to GGUF, else prompt-lookup.
        let model_drafter = draft_model
            .and_then(|m| m.as_any().downcast_ref::<GgufGenerator>())
            .map(GgufBlockDraftModel::new);
        let lookup_drafter = PromptLookupDraft::new(
            self.spec_config.prompt_lookup_ngram,
            self.spec_config.max_draft_tokens,
        );
        let drafter: &dyn BlockDraftModel = match &model_drafter {
            Some(d) => d,
            None => &lookup_drafter,
        };
        let estimator = HeuristicConfidenceEstimator::new(cfg.temperature, cfg.repetition_penalty);
        let scheduler = AdaptiveVerificationScheduler::new(self.spec_config.clone());
        let executor = AdaptiveSpeculativeExecutor::new(
            drafter,
            &verifier,
            &estimator,
            &scheduler,
            self.spec_telemetry.as_ref(),
            self.spec_config.max_draft_tokens,
        );
        let out_tokens = executor
            .run(&prompt_tokens, params.max_tokens)
            .await
            .map_err(|e| InferenceError::ExecutionFailed(e.to_string()))?;
        Self::into_result(target_gen, out_tokens, prompt_tokens.len(), params)
    }

    /// Detokenize the generated tokens into an `InferenceResult`. The
    /// executor stops at the end-of-generation token or at `max_tokens`, so
    /// reaching the limit is `MaxTokens` and anything shorter is `Stop`.
    #[cfg(all(feature = "gguf", feature = "advanced"))]
    fn into_result(
        target_gen: &crate::engine::gguf::GgufGenerator,
        out_tokens: Vec<u32>,
        prompt_tokens: usize,
        params: &InferenceParams,
    ) -> Result<InferenceResult, InferenceError> {
        use crate::engine::FinishReason;
        let tokens_generated = out_tokens.len();
        let text = target_gen
            .detokenize(&out_tokens)
            .map_err(|e| InferenceError::ExecutionFailed(e.to_string()))?;
        let reason = if tokens_generated >= params.max_tokens {
            FinishReason::MaxTokens
        } else {
            FinishReason::Stop
        };
        Ok(InferenceResult {
            output: text,
            tokens_generated,
            finished: true,
            prompt_tokens: Some(prompt_tokens),
            finish_reason: Some(reason),
        })
    }
}

// Operator speculation on the worker's unary path (GG_CORE_SPECULATIVE).
#[path = "inference_speculative_controlled.rs"]
mod controlled;

#[cfg(test)]
mod b21d_security_tests {
    use crate::engine::InferenceEngine;

    /// B-21d / THREAT_MODEL §4.3 (Model Loading): speculation introduces no
    /// path-traversal surface. `register_draft_pair` takes model **ids**, not paths,
    /// and performs no load — a traversal-looking draft id is simply an unresolved id
    /// (inert until it names an already-registered, allowlist-validated model). The
    /// allowlist is enforced upstream in `models/loader.rs` at load time; the
    /// speculative path only looks up `Arc<dyn Model>` by id.
    #[tokio::test]
    async fn speculative_draft_pair_cannot_bypass_model_allowlist() {
        let engine = InferenceEngine::new(2048);
        engine
            .register_draft_pair("target".into(), "../../etc/passwd".into())
            .await;
        assert!(
            engine.get_model("../../etc/passwd").await.is_err(),
            "a traversal-looking draft id must never resolve to a loaded model"
        );
        assert!(
            engine.get_model("target").await.is_err(),
            "registering a draft pair must not load the target either"
        );
    }
}
