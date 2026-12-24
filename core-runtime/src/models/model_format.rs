//! The file format a loaded model came from, for registry listings (#289).
//!
//! Derived from the concrete backend type, never from the path or a
//! caller-supplied string, so a listing cannot claim a format the runtime
//! did not load.

use crate::engine::gguf::GgufGenerator;
use crate::engine::onnx::{OnnxClassifier, OnnxEmbedder};
use crate::engine::Model;

/// `"gguf"`, `"onnx"`, or `"unknown"` for a backend this runtime cannot name
/// (for example a test double).
pub(crate) fn format_of(model: &dyn Model) -> &'static str {
    let any = model.as_any();
    if any.is::<GgufGenerator>() {
        "gguf"
    } else if any.is::<OnnxClassifier>() || any.is::<OnnxEmbedder>() {
        "onnx"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::format_of;
    use crate::engine::{InferenceCapability, InferenceConfig, InferenceError};
    use crate::engine::{InferenceInput, InferenceOutput, Model};

    struct Double;

    #[async_trait::async_trait]
    impl Model for Double {
        fn model_id(&self) -> &str {
            "double"
        }
        fn capabilities(&self) -> &[InferenceCapability] {
            &[]
        }
        fn memory_usage(&self) -> usize {
            0
        }
        async fn infer(
            &self,
            _: &InferenceInput,
            _: &InferenceConfig,
        ) -> Result<InferenceOutput, InferenceError> {
            Err(InferenceError::ModelError("double".into()))
        }
        async fn unload(&mut self) -> Result<(), InferenceError> {
            Ok(())
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn an_unnamed_backend_reports_unknown_not_a_guess() {
        assert_eq!(format_of(&Double), "unknown");
    }
}
