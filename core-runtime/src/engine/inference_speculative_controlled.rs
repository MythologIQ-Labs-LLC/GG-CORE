//! Operator speculation on the daemon and embedded unary paths (`GG_CORE_SPECULATIVE`).
//!
//! `configure_operator_speculation` applies the operator mode once at
//! startup; `try_speculative_controlled` is entered from `run_controlled`
//! (the scheduler worker's unary path) through the hook in
//! `integrator.patch`. It respects the admission fence (a fenced or missing
//! draft is a miss, `try_admit_draft`), never waits for the draft while
//! holding the target, polls the request's `StopControl` before every
//! prefill chunk and step, and yields exactly one terminal result: any miss
//! returns `None` and the caller runs the plain path. Streaming requests are
//! not speculated.

#[cfg(feature = "gguf")]
use std::sync::Arc;

use super::super::InferenceError;
#[cfg(feature = "gguf")]
use super::super::{InferenceParams, InferenceResult};
use crate::engine::gguf::SpeculativeMode;
use crate::engine::InferenceEngine;
#[cfg(feature = "gguf")]
use crate::engine::{Model, StopControl};
use crate::models::speculative_config::{AdaptiveMode, AdaptiveSpeculativeConfig};

/// Draft-pair key that applies to every target. IPC refuses an empty model
/// id, so no request can name it.
pub(crate) const ANY_TARGET: &str = "";

impl InferenceEngine {
    /// Apply the operator mode: `Off` changes nothing (speculation stays
    /// off by default); `Draft(id)` enables balanced adaptive speculation
    /// with `id` as the draft for every other target; `Mtp` is refused.
    pub fn configure_operator_speculation(
        &mut self,
        mode: &SpeculativeMode,
    ) -> Result<(), InferenceError> {
        let draft = match mode {
            SpeculativeMode::Off => return Ok(()),
            SpeculativeMode::Mtp => {
                return Err(InferenceError::InvalidParams(
                    "GG_CORE_SPECULATIVE=mtp is not served by this build".into(),
                ))
            }
            SpeculativeMode::Draft(id) => id.clone(),
        };
        self.draft_pairs
            .try_write()
            .map_err(|_| InferenceError::ExecutionFailed("draft pairs are locked".into()))?
            .insert(ANY_TARGET.to_string(), draft);
        self.spec_config = AdaptiveSpeculativeConfig {
            enabled: true,
            mode: AdaptiveMode::Balanced,
            ..Default::default()
        };
        Ok(())
    }

    /// The draft for `target_id`, admitted through the fence: a registered
    /// pair for this target, else the operator's any-target draft. `None`
    /// when speculation is off, the draft is the target, or it is fenced or
    /// not registered.
    #[cfg(feature = "gguf")]
    pub(crate) async fn admitted_operator_draft(&self, target_id: &str) -> Option<Arc<dyn Model>> {
        if !self.spec_config.is_active() {
            return None;
        }
        let draft_id = {
            let pairs = self.draft_pairs.read().await;
            pairs
                .get(target_id)
                .or_else(|| pairs.get(ANY_TARGET))?
                .clone()
        };
        if draft_id == target_id {
            return None;
        }
        self.try_admit_draft(&draft_id).await
    }

    /// Speculative unary generation for the worker path, or `None` to run
    /// the plain path (miss, ineligible request, or no free draft slot).
    #[cfg(feature = "gguf")]
    // Entered from `InferenceEngine::run_controlled` (advanced builds).
    pub(crate) async fn try_speculative_controlled(
        &self,
        target_id: &str,
        target: &Arc<dyn Model>,
        prompt: &str,
        params: &InferenceParams,
        control: &StopControl,
        budget: (
            Option<usize>,
            Option<&mut crate::memory::ResourceGuard>,
            bool,
        ),
    ) -> Option<Result<InferenceResult, InferenceError>> {
        use crate::engine::gguf::{GgufGenerator, SpeculativeRun};

        let target_gen = target.as_any().downcast_ref::<GgufGenerator>()?;
        let (cap, guard, allow_lookup) = budget;
        let mut config = params.to_config();
        if !self.spec_config.is_active() || config.temperature > 0.0 || control.should_stop() {
            return None;
        }
        let draft = self.admitted_operator_draft(target_id).await;
        let draft_gen = draft
            .as_ref()
            .and_then(|model| model.as_any().downcast_ref::<GgufGenerator>());
        if draft_gen.is_none() && !allow_lookup {
            return None;
        }
        let scratch = target_gen.speculative_scratch_estimate(
            draft_gen.unwrap_or(target_gen),
            self.spec_config.max_draft_tokens,
        )?;
        if !admit_scratch(scratch, (cap, guard)) {
            return None;
        }
        config.max_memory_bytes = Some(scratch);
        let check = || control.should_stop();
        let run = SpeculativeRun {
            config: &self.spec_config,
            telemetry: self.spec_telemetry.as_ref(),
        };
        let out = match draft_gen {
            Some(draft) => {
                target_gen
                    .speculative_unary(draft, prompt, &config, run, Some(&check))
                    .await
            }
            None => {
                target_gen
                    .speculative_lookup(prompt, &config, run, Some(&check))
                    .await
            }
        };
        match out {
            Ok(None) => None,
            Ok(Some(gen)) => Some(outcome(gen, config.timeout_ms)),
            Err(e) => Some(Err(InferenceError::ExecutionFailed(e.to_string()))),
        }
    }
}

/// Additional speculative scratch allowance, not a measured native peak.
#[cfg(feature = "gguf")]
fn admit_scratch(
    bytes: usize,
    (cap, guard): (Option<usize>, Option<&mut crate::memory::ResourceGuard>),
) -> bool {
    if cap.is_some_and(|limit| bytes > limit) {
        return false;
    }
    guard.is_none_or(|guard| guard.try_grow_working(bytes).is_ok())
}

/// Map a backend result the way `infer_controlled` does: a stopped request
/// is never a partial success.
#[cfg(feature = "gguf")]
fn outcome(
    gen: crate::engine::GenerationResult,
    timeout_ms: u64,
) -> Result<InferenceResult, InferenceError> {
    use crate::engine::FinishReason;
    match gen.finish_reason {
        FinishReason::Cancelled => Err(InferenceError::Cancelled),
        FinishReason::Timeout => Err(InferenceError::DeadlineExceeded { timeout_ms }),
        _ => Ok(InferenceResult::from(gen)),
    }
}

#[cfg(all(test, feature = "gguf"))]
#[path = "inference_speculative_controlled_tests.rs"]
mod tests;
