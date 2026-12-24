//! Controlled model inference and context guards, split from inference.rs.
//! Cancellation wins even if a backend completed partial output.
//!
//! A request may carry a prefix-reuse scope (`ReuseScope`, derived per
//! authenticated IPC session). It changes execution only for a GGUF model
//! loaded with `GG_CORE_PREFIX_CACHE=on`; `None`, the policy off, or any
//! other model runs exactly the unscoped path (`Model::infer_cancellable`).

use std::sync::Arc;

use super::{InferenceEngine, InferenceError, InferenceParams, InferenceResult};
use crate::engine::{
    FinishReason, InferenceConfig, InferenceInput, InferenceOutput, Model, ReuseScope, StopControl,
};

/// A backend stop check shared with the native generation loop.
type StopCheck<'a> = &'a (dyn Fn() -> bool + Send + Sync);

impl InferenceEngine {
    /// Run inference under an explicit stop control (queue-owned cancel flag
    /// and deadline), without a reuse scope. A stopped request always
    /// returns `Cancelled` or `DeadlineExceeded`, never a partial success.
    /// The worker calls [`Self::run_scoped_admitted`]; this form serves tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn run_controlled(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
        control: &StopControl,
        max_memory_bytes: Option<usize>,
    ) -> Result<InferenceResult, InferenceError> {
        self.run_scoped(model_id, prompt, params, control, max_memory_bytes, None)
            .await
    }

    /// [`Self::run_controlled`] for a request that may reuse KV kept by an
    /// earlier request with the same `scope`. Operator speculation, when
    /// configured and eligible, runs first and never reuses.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn run_scoped(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
        control: &StopControl,
        max_memory_bytes: Option<usize>,
        scope: Option<ReuseScope>,
    ) -> Result<InferenceResult, InferenceError> {
        self.run_scoped_admitted(
            model_id,
            prompt,
            params,
            control,
            (max_memory_bytes, None),
            scope,
        )
        .await
    }

    /// The native worker owns the existing reservation for the whole call.
    /// Speculation may extend it after admitting the exact target and draft.
    pub(crate) async fn run_scoped_admitted(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
        control: &StopControl,
        budget: (Option<usize>, Option<&mut crate::memory::ResourceGuard>),
        scope: Option<ReuseScope>,
    ) -> Result<InferenceResult, InferenceError> {
        let (max_memory_bytes, guard) = budget;
        #[cfg(not(all(feature = "gguf", feature = "advanced")))]
        let _ = guard;
        params.validate()?;
        if let Some(stopped) = control.stop_error() {
            return Err(stopped);
        }
        let model = self.admit(model_id, Some(control)).await?;
        self.check_context(prompt)?;
        // Operator speculation (GG_CORE_SPECULATIVE, off by default); any
        // miss runs the plain path. A stop always wins over its result.
        #[cfg(all(feature = "gguf", feature = "advanced"))]
        if let Some(r) = self
            .try_speculative_controlled(
                model_id,
                &model,
                prompt,
                params,
                control,
                (max_memory_bytes, guard, false),
            )
            .await
        {
            return match control.stop_error() {
                Some(stopped) => Err(stopped),
                None => r,
            };
        }
        Self::infer_controlled(&model, prompt, params, max_memory_bytes, control, scope).await
    }

    /// Conservative bytes-per-token estimate for context check.
    pub(super) const BYTES_PER_TOKEN: usize = 4;

    pub(super) fn check_context(&self, prompt: &str) -> Result<(), InferenceError> {
        let estimated_tokens = prompt.len() / Self::BYTES_PER_TOKEN;
        if estimated_tokens > self.max_context_length {
            return Err(InferenceError::ContextExceeded {
                max: self.max_context_length,
                got: estimated_tokens,
            });
        }
        Ok(())
    }

    pub(super) async fn infer_controlled(
        model: &Arc<dyn Model>,
        prompt: &str,
        params: &InferenceParams,
        max_memory_bytes: Option<usize>,
        control: &StopControl,
        scope: Option<ReuseScope>,
    ) -> Result<InferenceResult, InferenceError> {
        // `max_memory_bytes` is the per-request working budget the worker
        // already reserved; resident weights are accounted at load. It is
        // passed to the backend, never compared against model weights.
        let mut config = params.to_config();
        config.max_memory_bytes = max_memory_bytes;

        let input = InferenceInput::Text(prompt.to_string());
        let check = || control.should_stop();
        let output = infer_output(model, &input, &config, &check, scope).await;
        // A stop observed at or after a checkpoint wins over whatever the
        // backend returned: partial output must never look like success.
        if let Some(stopped) = control.stop_error() {
            return Err(stopped);
        }
        let output = output.map_err(|e| InferenceError::ExecutionFailed(e.to_string()))?;

        match output {
            InferenceOutput::Generation(gen) if gen.finish_reason == FinishReason::Cancelled => {
                Err(InferenceError::Cancelled)
            }
            InferenceOutput::Generation(gen) if gen.finish_reason == FinishReason::Timeout => {
                Err(InferenceError::DeadlineExceeded {
                    timeout_ms: config.timeout_ms,
                })
            }
            InferenceOutput::Generation(gen) => Ok(InferenceResult::from(gen)),
            _ => Err(InferenceError::ExecutionFailed(
                "Model returned non-generation output".into(),
            )),
        }
    }
}

/// The backend call: scoped GGUF generation when the scope can take effect
/// ([`reuse_target`]), else exactly `Model::infer_cancellable`.
pub(super) async fn infer_output(
    model: &Arc<dyn Model>,
    input: &InferenceInput,
    config: &InferenceConfig,
    check: StopCheck<'_>,
    scope: Option<ReuseScope>,
) -> Result<InferenceOutput, crate::engine::InferenceError> {
    #[cfg(feature = "gguf")]
    if let Some((generator, scope)) = reuse_target(model.as_ref(), scope) {
        return generator.infer_scoped(input, config, Some(check), scope);
    }
    #[cfg(not(feature = "gguf"))]
    let _ = scope;
    model.infer_cancellable(input, config, Some(check)).await
}

/// The GGUF generator and scope when `scope` can change execution: a
/// scope is present and the model is a GGUF generator whose prefix reuse
/// is enabled. Anything else (`None`) keeps today's unscoped path.
#[cfg(feature = "gguf")]
pub(super) fn reuse_target(
    model: &dyn Model,
    scope: Option<ReuseScope>,
) -> Option<(&crate::engine::gguf::GgufGenerator, ReuseScope)> {
    let scope = scope?;
    let generator = model
        .as_any()
        .downcast_ref::<crate::engine::gguf::GgufGenerator>()?;
    generator
        .prefix_cache_enabled()
        .then_some((generator, scope))
}

#[cfg(test)]
#[path = "inference_scope_tests.rs"]
mod scope_tests;
