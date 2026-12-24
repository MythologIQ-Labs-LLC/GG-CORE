//! Typed (embedding / classification) entry point of the secure façade (#171).
//!
//! The embedded (Rust / C FFI / Python) counterpart of the daemon's typed
//! worker (`scheduler/worker_typed.rs`), with the same controls in the same
//! order: parameter and input validation, ingress scan of every input text,
//! per-request working-memory admission, engine execution under a deadline
//! (capability check and output validation happen in the engine), then
//! egress sanitization of model-produced label text. There is no ONNX- or
//! task-specific bypass, and the engine is never reached around this path.

use crate::engine::inference::InferenceError;
use crate::engine::{
    InferenceCapability, InferenceInput, InferenceOutput, InferenceParams, StopControl,
};
use crate::memory::ResourceGuard;
use crate::telemetry;
use crate::Runtime;

use super::REJECTION_MESSAGE;

/// Refusal for a model whose metadata cannot bound its working memory
/// (same decision as the daemon worker's admission; fail closed).
const UNBOUNDED: &str = "Memory admission refused: this model's working memory cannot be bounded from its metadata; no native allocation was attempted";

impl Runtime {
    /// Typed inference (embedding or text classification) through the
    /// secure façade.
    ///
    /// Validation → ingress scan of every text (any block ⇒
    /// `SecurityRejected`) → working-memory admission → engine (capability
    /// check, deadline, output validation) → egress sanitize of labels.
    /// Embedding vectors are numeric and were validated by the engine
    /// (dimensions and finiteness). `timeout_ms`: `None` means no deadline;
    /// `Some(0)` is refused as invalid.
    pub async fn infer_typed(
        &self,
        model_id: &str,
        input: InferenceInput,
        capability: InferenceCapability,
        timeout_ms: Option<u64>,
    ) -> Result<InferenceOutput, InferenceError> {
        let params = InferenceParams {
            timeout_ms,
            ..InferenceParams::default()
        };
        params.validate()?;
        input
            .validate()
            .map_err(|e| InferenceError::InvalidParams(e.to_string()))?;
        self.scan_typed_ingress(model_id, &input)?;
        let control = StopControl::from_timeout(None, timeout_ms);
        // Held until the engine call returns: the reservation covers the
        // whole native execution, as in the worker.
        let _guard = self.admit_typed(model_id).await?;
        let max_memory = Some(self.resource_limits.max_memory_per_call());
        let output = self
            .inference_engine
            .run_typed_controlled(model_id, &input, capability, &params, &control, max_memory)
            .await?;
        self.sanitize_typed(model_id, output)
    }

    /// Scan every input text; any blocked text rejects the whole request.
    /// Each scan is recorded without content. Leak-safe rejection message.
    fn scan_typed_ingress(
        &self,
        model_id: &str,
        input: &InferenceInput,
    ) -> Result<(), InferenceError> {
        for text in typed_texts(input) {
            let verdict = self.security.scan_prompt(text);
            telemetry::record_security_scan(
                model_id,
                verdict.latency_us,
                verdict.risk_score,
                !verdict.allowed,
            );
            if !verdict.allowed {
                return Err(InferenceError::SecurityRejected(REJECTION_MESSAGE.into()));
            }
        }
        Ok(())
    }

    /// Reserve this request's working memory before the backend allocates:
    /// the model's metadata estimate when known, else the configured
    /// per-call fallback. Resident weights were reserved once at load.
    async fn admit_typed(&self, model_id: &str) -> Result<ResourceGuard, InferenceError> {
        let limits = &self.resource_limits;
        let bytes = match self
            .inference_engine
            .working_memory_estimate(model_id)
            .await
        {
            Some(usize::MAX) => {
                telemetry::record_admission_rejection(model_id, UNBOUNDED);
                return Err(InferenceError::ExecutionFailed(UNBOUNDED.into()));
            }
            Some(estimate) => estimate,
            None => limits.max_memory_per_call(),
        };
        limits.try_acquire_working(bytes).map_err(|e| {
            telemetry::record_admission_rejection(model_id, &e.to_string());
            match e {
                crate::engine::InferenceError::MemoryExceeded { used, limit } => {
                    InferenceError::MemoryExceeded { used, limit }
                }
                other => InferenceError::ExecutionFailed(other.to_string()),
            }
        })
    }

    /// Classification labels are model-produced text: pass them through the
    /// same egress sanitizer as generated text. Other outputs pass through.
    fn sanitize_typed(
        &self,
        model_id: &str,
        output: InferenceOutput,
    ) -> Result<InferenceOutput, InferenceError> {
        match output {
            InferenceOutput::Classification(mut c) => {
                let mut redactions = 0u64;
                let mut clean = |label: &mut String| {
                    let s = self.security.sanitize_output(label);
                    redactions += s.redactions as u64;
                    *label = s.output;
                };
                clean(&mut c.label);
                for (label, _) in &mut c.all_labels {
                    clean(label);
                }
                telemetry::record_output_sanitize(model_id, 0, redactions);
                if !c.has_valid_scores() {
                    return Err(InferenceError::SecurityRejected(
                        "classification labels violate the typed contract after sanitization"
                            .into(),
                    ));
                }
                Ok(InferenceOutput::Classification(c))
            }
            other => Ok(other),
        }
    }
}

/// Every text an input carries (chat input is refused later by the engine,
/// but is still scanned first so no text skips ingress policy).
fn typed_texts(input: &InferenceInput) -> Vec<&str> {
    match input {
        InferenceInput::Text(text) => vec![text.as_str()],
        InferenceInput::TextBatch(batch) => batch.iter().map(String::as_str).collect(),
        InferenceInput::ChatMessages(messages) => {
            messages.iter().map(|m| m.content.as_str()).collect()
        }
    }
}
