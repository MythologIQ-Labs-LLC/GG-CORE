//! Secure facade's unary compute boundary: exact-instance admission and
//! prepared speculation. Preserves the embedded degraded-context policy.

use super::{InferenceEngine, InferenceError, InferenceParams, InferenceResult};
use crate::engine::{Model, StopControl};
use crate::memory::{ResourceGuard, ResourceLimits};

impl InferenceEngine {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn run(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
    ) -> Result<InferenceResult, InferenceError> {
        self.run_embedded(model_id, prompt, params, None).await
    }

    /// Embedded Rust/C/Python inference shares the runtime's resident and
    /// working-memory ledger. The exact model Arc remains held across work.
    pub(crate) async fn run_embedded(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
        limits: Option<&ResourceLimits>,
    ) -> Result<InferenceResult, InferenceError> {
        params.validate()?;
        let control = StopControl::from_timeout(None, params.timeout_ms);
        let model = self.admit(model_id, Some(&control)).await?;
        let prompt = self.apply_degraded_context(prompt)?;
        #[allow(unused_mut)]
        let mut guard = limits
            .map(|limits| reserve(model.as_ref(), limits, model_id))
            .transpose()?;
        let cap = limits.map(|limits| {
            limits
                .per_call_ceiling()
                .unwrap_or_else(|| limits.max_memory_per_call())
        });
        if let Some(error) = control.stop_error() {
            return Err(error);
        }
        #[cfg(all(feature = "gguf", feature = "advanced"))]
        if let Some(result) = self
            .try_speculative_controlled(
                model_id,
                &model,
                &prompt,
                params,
                &control,
                (cap, guard.as_mut(), true),
            )
            .await
        {
            return control.stop_error().map_or(result, Err);
        }
        let result = Self::infer_controlled(&model, &prompt, params, cap, &control, None).await;
        drop(guard);
        result
    }
}

fn reserve(
    model: &dyn Model,
    limits: &ResourceLimits,
    model_id: &str,
) -> Result<ResourceGuard, InferenceError> {
    let bytes = match model.working_memory_estimate() {
        Some(usize::MAX) => {
            let message = "embedded working memory cannot be bounded";
            crate::telemetry::record_admission_rejection(model_id, message);
            return Err(InferenceError::ExecutionFailed(message.into()));
        }
        Some(bytes) => bytes,
        None => limits.max_memory_per_call(),
    };
    limits.try_acquire_working(bytes).map_err(|error| {
        crate::telemetry::record_admission_rejection(model_id, &error.to_string());
        match error {
            crate::engine::InferenceError::MemoryExceeded { used, limit } => {
                InferenceError::MemoryExceeded { used, limit }
            }
            other => InferenceError::ExecutionFailed(other.to_string()),
        }
    })
}

#[cfg(test)]
#[path = "inference_embedded_tests.rs"]
mod tests;
