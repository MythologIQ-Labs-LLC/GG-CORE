//! Exact-instance admission for structured inference (#315).
//! The worker owns resource accounting, native execution and egress.

use super::{InferenceEngine, InferenceError, InferenceParams};
use crate::engine::{GgufGenerator, InferenceInput, Model, StopControl};
use std::sync::Arc;

impl InferenceEngine {
    pub(crate) async fn admit_structured(
        &self,
        model_id: &str,
        prompt: &str,
        params: &InferenceParams,
        control: &StopControl,
    ) -> Result<Arc<dyn Model>, InferenceError> {
        params.validate()?;
        if params.stream || params.timeout_ms.is_none() || params.max_tokens > 4096 {
            return Err(InferenceError::InvalidParams(
                "structured inference requires unary execution, a deadline and at most 4096 output tokens".into(),
            ));
        }
        InferenceInput::Text(prompt.to_owned())
            .validate()
            .map_err(|_| InferenceError::InvalidParams("invalid structured prompt".into()))?;
        self.check_context(prompt)?;
        if let Some(error) = control.stop_error() {
            return Err(error);
        }
        let model = self.admit(model_id, Some(control)).await?;
        if !model.as_any().is::<GgufGenerator>() {
            return Err(InferenceError::InvalidParams(
                "structured inference requires a native GGUF model".into(),
            ));
        }
        if let Some(error) = control.stop_error() {
            return Err(error);
        }
        Ok(model)
    }
}
