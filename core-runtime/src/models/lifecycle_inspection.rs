//! Coherent, read-only lifecycle/engine instance observation (#50).
//!
//! Follow the existing index -> engine lock order. No lease escapes, and
//! visitors are synchronous: they must not acquire locks or call inference.

use super::{ModelHandle, ModelLifecycle};
use crate::engine::{InferenceEngine, Model};

impl ModelLifecycle {
    pub(crate) async fn inspect_registered_models(
        &self,
        engine: &InferenceEngine,
        mut visit: impl FnMut(&str, ModelHandle, &dyn Model),
    ) {
        if !std::ptr::eq(self.engine.as_ref(), engine) {
            // Fail closed, but observably: a mis-wired caller must not read
            // "no models" as a truthful snapshot.
            tracing::warn!(
                target: "gg_core::models",
                "instance inspection called with a foreign engine; reporting no models"
            );
            return;
        }
        let index = self.index.read().await;
        engine
            .inspect_models(|id, model| {
                let Some(handle) = index.get_handle(id) else {
                    return;
                };
                let Some(resident) = index.residents.get(id) else {
                    return;
                };
                if resident.matches_model(model) {
                    visit(id, handle, model);
                }
            })
            .await;
    }
}
