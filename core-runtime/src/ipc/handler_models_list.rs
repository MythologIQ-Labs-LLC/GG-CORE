//! `ModelsRequest` listing (sidecar of `handler.rs`, Section 4 Razor).
//!
//! Authenticated sessions also receive each loaded model's task
//! capabilities (#171) and its lifecycle model ID (WS2): the ID is what a
//! cold switch names as `from_id`, and it can differ from the display name
//! (the file stem) when the model was loaded with an explicit ID.

use std::collections::HashMap;

use super::{format_system_time, IpcHandler};
use crate::engine::InferenceCapability;
use crate::ipc::protocol::{ModelInfo, ModelsListResponse};
use crate::ipc::protocol_typed::capability_name;
use crate::models::LoadedModelInfo;

/// A loaded model's lifecycle ID and capabilities (authenticated only).
type Identity = (String, Vec<InferenceCapability>);

impl IpcHandler {
    pub(super) async fn handle_models_request(&self, authenticated: bool) -> ModelsListResponse {
        let mut models = self.model_registry.list_models().await;
        self.append_releasing(&mut models);
        let total_memory_bytes = models.iter().map(|m| m.memory_bytes).sum();

        let mut identities: HashMap<u64, Identity> = HashMap::new();
        for m in models.iter().filter(|_| authenticated) {
            if let Some(id) = self.model_lifecycle.get_model_id(m.handle_id).await {
                let caps = self.inference_engine.model_capabilities(&id).await;
                identities.insert(m.handle_id, (id, caps));
            }
        }
        let models = models
            .into_iter()
            .map(|m| {
                let identity = identities.remove(&m.handle_id);
                model_info(m, identity)
            })
            .collect();
        ModelsListResponse {
            models,
            total_memory_bytes,
        }
    }
}

fn model_info(m: LoadedModelInfo, identity: Option<Identity>) -> ModelInfo {
    let (model_id, caps) = identity.map_or((None, Vec::new()), |(id, caps)| (Some(id), caps));
    let avg_latency_ms = if m.request_count > 0 {
        m.total_latency_ms / m.request_count as f64
    } else {
        0.0
    };
    ModelInfo {
        handle_id: m.handle_id,
        model_id,
        name: m.name,
        format: m.format,
        size_bytes: m.size_bytes,
        memory_bytes: m.memory_bytes,
        state: m.state.as_str().to_string(),
        request_count: m.request_count,
        avg_latency_ms,
        loaded_at: format_system_time(m.loaded_at),
        capabilities: caps
            .into_iter()
            .map(|c| capability_name(c).to_string())
            .collect(),
    }
}
