//! Coherent, read-only lifecycle/engine instance observation (#50).
//!
//! Follow the existing index -> engine lock order. No lease escapes, and
//! visitors are synchronous: they must not acquire locks or call inference.
//!
//! Custody: each visited instance is paired with the verified source recorded
//! for exactly its handle, if any. Sources are copied under the leaf sources
//! mutex while the index read lock is held, and the mutex is released before
//! the engine await. Every unload forgets its source under the index *write*
//! lock, so no source can be forgotten (or its handle replaced) while this
//! observation holds the read lock; a concurrent `record_source` may or may
//! not be seen, and an unseen one reads as unverified (fail closed).

use super::{ModelHandle, ModelLifecycle, ModelSource};
use crate::engine::{InferenceEngine, Model};

impl ModelLifecycle {
    pub(crate) async fn inspect_registered_models(
        &self,
        engine: &InferenceEngine,
        mut visit: impl FnMut(&str, ModelHandle, &dyn Model, Option<&ModelSource>),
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
        let sources = self.ops.snapshot();
        engine
            .inspect_models(|id, model| {
                let Some(handle) = index.get_handle(id) else {
                    return;
                };
                let Some(resident) = index.residents.get(id) else {
                    return;
                };
                if resident.matches_model(model) {
                    visit(id, handle, model, sources.get(&handle.id()));
                }
            })
            .await;
    }
}
