//! Model lifecycle IPC payloads (B-41, issue #106).
//!
//! Request/response bodies for authenticated model load/unload over IPC.
//! Load/unload *failures* (rejected path, duplicate id, missing backend) are
//! ordinary responses with `success: false` — only authentication failures
//! terminate the connection (standard server behavior).

use serde::{Deserialize, Serialize};

/// Request to load a model from a `base_path`-relative path.
///
/// The path is constrained server-side by `ModelLoader::validate_path`
/// (NUL rejection, lexical normalization, `models/`/`tokenizers/` allowlist);
/// callers never gain filesystem traversal authority.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelLoadRequest {
    /// Path relative to the daemon's configured base path.
    pub path: String,
    /// Optional explicit model id; defaults to the model file stem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Optional pinned inventory (`protocol_artifact_pin`); with
    /// `artifact_set_sha256`, the load is refused unless it binds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_manifest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_set_sha256: Option<String>,
}

/// Result of a load request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelLoadResponse {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ModelLoadResponse {
    pub fn success(model_id: String, handle_id: u64) -> Self {
        Self {
            success: true,
            model_id: Some(model_id),
            handle_id: Some(handle_id),
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            success: false,
            model_id: None,
            handle_id: None,
            error: Some(message.into()),
        }
    }
}

/// Request to unload a loaded model by id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelUnloadRequest {
    pub model_id: String,
}

/// Result of an unload request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelUnloadResponse {
    pub success: bool,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ModelUnloadResponse {
    pub fn success(model_id: String) -> Self {
        Self {
            success: true,
            model_id,
            error: None,
        }
    }

    pub fn error(model_id: String, message: impl Into<String>) -> Self {
        Self {
            success: false,
            model_id,
            error: Some(message.into()),
        }
    }
}

/// One entry of a `ModelsRequest` listing (moved from `protocol_types`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub handle_id: u64,
    /// Lifecycle model ID (what `models switch` takes as `from_id`), for
    /// authenticated sessions; may differ from `name` (the file stem).
    /// Absent from older daemons and from unauthenticated listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub name: String,
    pub format: String,
    pub size_bytes: u64,
    pub memory_bytes: u64,
    pub state: String,
    pub request_count: u64,
    pub avg_latency_ms: f64,
    pub loaded_at: String,
    /// Tasks the loaded model serves (`text_generation`, `embedding`,
    /// `text_classification`). Absent from older daemons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsListResponse {
    pub models: Vec<ModelInfo>,
    pub total_memory_bytes: u64,
}
