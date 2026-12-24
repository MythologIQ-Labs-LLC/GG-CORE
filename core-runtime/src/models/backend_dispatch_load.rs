//! The dispatcher's load body with its typed failure category (#137 R3).
//! Split from `backend_dispatch.rs` (Section 4 razor); the public
//! [`load_model_dispatch_for_workers`](super::load_model_dispatch_for_workers)
//! drops the category and keeps its signature and errors.

use std::path::Path;
use std::sync::Arc;

use super::{plan_backend, BackendChoice};
use crate::engine::error::InferenceError;
use crate::engine::gguf::load_gguf_model;
use crate::engine::onnx::{load_onnx_from_manifest, OnnxConfig};
use crate::engine::Model;
use crate::models::integrity::{
    check_identity_unchanged, custody_identity, verify_manifest_hash_caused, FileIdentity,
};
use crate::models::load_cause::Caused;
use crate::models::split_custody::{verify_companions, CompanionCustody};

/// Verify, load and re-check exactly as before; a manifest digest mismatch
/// carries [`LoadCause::DigestMismatch`](crate::models::load_cause::LoadCause).
pub(crate) fn load_dispatch_caused(
    model_path: &Path,
    model_id: &str,
    workers: usize,
) -> Result<Arc<dyn Model>, Caused<InferenceError>> {
    let choice = plan_backend(model_path)?;
    let hashed = custody(model_path, &choice)?;
    // Every other file of a split GGUF is pinned and hashed before the
    // backend opens it by name; a single-file model has no companions.
    let companions = match &choice {
        BackendChoice::GgufManifest(m) => verify_companions(model_path, Some(m))?,
        BackendChoice::GgufDefault => verify_companions(model_path, None)?,
        _ => CompanionCustody::default(),
    };
    let model = match choice {
        BackendChoice::Onnx(m) => load_onnx_from_manifest(&m, model_path, &OnnxConfig::default()),
        BackendChoice::GgufManifest(_) | BackendChoice::GgufDefault => {
            // Both manifest-free and verified GGUF models use the same
            // configured loader, with no model-family-specific behavior.
            let env = crate::config::load_gguf_config().map_err(|e| {
                InferenceError::ModelError(format!("invalid GGUF configuration: {e}"))
            })?;
            let gguf = super::gguf_load_config(&env, workers);
            load_gguf_model(model_path, model_id, &gguf)
        }
        BackendChoice::Unsupported(_) => unreachable!("unsupported backend rejected before load"),
    }?;
    if let Some(identity) = hashed {
        check_identity_unchanged(model_path, &identity)?;
    }
    companions.recheck()?;
    Ok(model)
}

/// The manifest digest (verified once, here) or manifest-free custody.
fn custody(
    model_path: &Path,
    choice: &BackendChoice,
) -> Result<Option<FileIdentity>, Caused<InferenceError>> {
    Ok(match choice {
        BackendChoice::Onnx(m) | BackendChoice::GgufManifest(m) => {
            Some(verify_manifest_hash_caused(model_path, m)?)
        }
        // No digest to verify, but the same regular-file custody: a
        // directory, FIFO, device or final symlink never reaches the backend.
        BackendChoice::GgufDefault => Some(custody_identity(model_path)?),
        BackendChoice::Unsupported(_) => None,
    })
}
