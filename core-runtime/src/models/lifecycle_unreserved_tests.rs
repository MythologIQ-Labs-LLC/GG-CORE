//! Plan v4 G: a limits-bearing lifecycle refuses unreserved prepared models.

use std::sync::Arc;

use super::super::super::resident_tests::{meta, setup};
use super::super::super::LifecycleError;
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceError, InferenceInput, InferenceOutput, Model,
};

/// Plan v4 G: contexts prepared without a reservation are never registered
/// under limits, with or without a reservation passed in.
struct Unreserved;

#[async_trait::async_trait]
impl Model for Unreserved {
    fn model_id(&self) -> &str {
        "unreserved"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        100
    }
    fn slots_admitted_by(&self, _: Option<&crate::memory::ResidentGuard>) -> bool {
        false
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        Err(InferenceError::ModelError("unused".into()))
    }
    async fn unload(&mut self) -> Result<(), InferenceError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[tokio::test(flavor = "current_thread")]
async fn an_unreserved_prepared_model_is_refused_under_limits() {
    let (lifecycle, limits) = setup(1_000);
    let plain = lifecycle
        .load("u".into(), meta("u", 100), Arc::new(Unreserved))
        .await;
    assert!(
        matches!(plain, Err(LifecycleError::LoadFailed(_))),
        "{plain:?}"
    );
    let guard = limits.reserve_resident(100).expect("reservation");
    let reserved = lifecycle
        .load_reserved(
            "u".into(),
            meta("u", 100),
            Arc::new(Unreserved),
            Some(guard),
        )
        .await;
    assert!(
        matches!(reserved, Err(LifecycleError::LoadFailed(_))),
        "{reserved:?}"
    );
    assert_eq!(limits.current_memory(), 0, "baseline after refusals");
    assert!(!lifecycle.is_loaded("u").await);
}
