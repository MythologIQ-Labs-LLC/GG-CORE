//! Cancellation-safe model-store registration for `InferenceEngine`
//! (Section 4 Razor child of `inference.rs`, #219).

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::RwLockWriteGuard;

use super::InferenceEngine;
use crate::engine::Model;
use crate::models::ModelHandle;

/// A model-store write permit, acquired before lifecycle registration
/// publishes anything. Its insert is synchronous so cancellation cannot
/// leave the registry and engine in different states (#219).
pub(crate) struct InferenceRegistration<'a> {
    models: RwLockWriteGuard<'a, HashMap<String, Arc<dyn Model>>>,
}

impl InferenceRegistration<'_> {
    pub(crate) fn insert(&mut self, model_id: String, model: Arc<dyn Model>) {
        self.models.insert(model_id, model);
    }

    /// Remove a model without awaiting once the cross-component locks exist.
    pub(crate) fn remove(&mut self, model_id: &str) {
        self.models.remove(model_id);
    }
}

impl InferenceEngine {
    /// Register a model for inference.
    pub async fn register_model(
        &self,
        model_id: String,
        _handle: ModelHandle,
        model: Arc<dyn Model>,
    ) {
        self.registration_writer().await.insert(model_id, model);
    }

    /// Unregister a model.
    pub async fn unregister_model(&self, model_id: &str) {
        // Drop the removed backend only after the write lock is released.
        let removed = self.models.write().await.remove(model_id);
        drop(removed);
    }

    /// Obtain a model-store writer without publishing side effects.
    pub(crate) async fn registration_writer(&self) -> InferenceRegistration<'_> {
        InferenceRegistration {
            models: self.models.write().await,
        }
    }
}
