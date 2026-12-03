//! Manifest-driven backend dispatch for the production model-load path.
//!
//! Resolves an optional sibling `manifest.json` next to a model file and
//! selects a supported backend explicitly. A missing manifest preserves the
//! historical GGUF default for GGUF files; manifest-driven ONNX embedding and
//! classification are dispatched separately. Unsupported formats and
//! incompatible declared capabilities fail closed, never silently masquerade
//! as GGUF. Backends return `Arc<dyn Model>` (B-29b-1), keeping the model
//! lifecycle neutral to architecture.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::engine::error::InferenceError;
use crate::engine::gguf::{load_gguf_model, GgufConfig};
use crate::engine::onnx::{load_onnx_from_manifest, plan_onnx_load, OnnxConfig};
use crate::engine::Model;
use crate::models::integrity::{
    check_identity_unchanged, custody_identity, verify_manifest_hash, FileIdentity,
};
use crate::models::manifest::{ModelArchitecture, ModelManifest};

/// Selected model backend. A manifest declaring an unknown serving format
/// MUST NOT downgrade into a different backend. Explicit GGUF manifests are
/// retained to validate their claimed capabilities before any model IO.
#[derive(Debug)]
pub enum BackendChoice {
    /// ONNX capability + labels must pass the ONNX load planner.
    Onnx(Box<ModelManifest>),
    /// GGUF with a manifest; validate the declared served capabilities.
    GgufManifest(Box<ModelManifest>),
    /// Historical, manifest-free GGUF path.
    GgufDefault,
    /// Known file type with no implemented inference backend.
    Unsupported(ModelArchitecture),
}

/// Pure, manifest-driven architecture routing. Qwen is only one model family
/// using GGUF, not the backend's identity or default model.
pub fn choose_backend(manifest: Option<ModelManifest>) -> BackendChoice {
    match manifest {
        None => BackendChoice::GgufDefault,
        Some(m) => match m.architecture {
            ModelArchitecture::Onnx => BackendChoice::Onnx(Box::new(m)),
            ModelArchitecture::Gguf => BackendChoice::GgufManifest(Box::new(m)),
            ModelArchitecture::SafeTensors => {
                BackendChoice::Unsupported(ModelArchitecture::SafeTensors)
            }
        },
    }
}

/// GGUF inference currently exposes text generation, not arbitrary manifest
/// capabilities. Fail closed rather than silently registering a GGUF model
/// as an embedder or classifier. Future added GGUF capabilities must earn
/// their own real-model serving-path qualification and update this contract.
fn validate_gguf_manifest(manifest: &ModelManifest) -> Result<(), InferenceError> {
    if manifest.capabilities.as_slice()
        != [crate::models::manifest::ModelCapability::TextGeneration]
    {
        return Err(InferenceError::ModelError(
            "GGUF serving currently supports exactly text_generation; manifest declares unsupported GGUF capabilities".into(),
        ));
    }
    Ok(())
}

/// Read a bounded, local manifest without following final symlinks.
///
/// Each model may now have its own adjacent `<filename>.manifest.json`
/// (e.g., `qwen.gguf.manifest.json`). This supports multiple independently
/// hashed GGUF/ONNX models in one allowed directory. A model-specific file
/// takes precedence; otherwise legacy single-model `manifest.json` remains
/// supported. A malformed/present dedicated file never falls back to legacy.
pub fn read_sibling_manifest(model_path: &Path) -> Result<Option<ModelManifest>, InferenceError> {
    const MAX_MANIFEST_BYTES: u64 = 1_048_576;
    let Some(file_name) = model_path.file_name() else {
        return Err(InferenceError::ModelError(
            "model path has no file name".into(),
        ));
    };
    let mut specific_name = file_name.to_os_string();
    specific_name.push(".manifest.json");
    let dedicated = model_path.with_file_name(specific_name);
    let legacy = model_path.with_file_name("manifest.json");

    // Metadata lookup distinguishes an absent dedicated manifest from a
    // present-but-invalid one; the latter must never downgrade to legacy.
    let manifest_path = match std::fs::symlink_metadata(&dedicated) {
        Ok(_) => dedicated,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => legacy,
        Err(e) => {
            return Err(InferenceError::ModelError(format!(
                "model-specific manifest cannot be inspected: {e}"
            )));
        }
    };
    let meta = match std::fs::symlink_metadata(&manifest_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(InferenceError::ModelError(format!(
                "manifest present but unreadable: {e}"
            )));
        }
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(InferenceError::ModelError(
            "manifest must be a regular non-symlink file".into(),
        ));
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(InferenceError::ModelError(
            "model manifest exceeds 1 MiB metadata limit".into(),
        ));
    }

    // The final-component no-follow open also prevents Unix symlink swaps
    // between the metadata check and open. Windows reparse/path race
    // qualification remains a required native security gate.
    let file = crate::models::integrity::open_nofollow(&manifest_path)?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| InferenceError::ModelError(format!("cannot read model manifest: {e}")))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(InferenceError::ModelError(
            "model manifest exceeds 1 MiB metadata limit".into(),
        ));
    }
    let json = std::str::from_utf8(&bytes)
        .map_err(|_| InferenceError::ModelError("model manifest is not UTF-8".into()))?;
    let manifest = ModelManifest::from_json(json)?;
    manifest.validate()?;
    Ok(Some(manifest))
}

/// Map the already parsed daemon settings into actual model-load settings.
/// `workers` = contexts the caller's path can run at once (thread policy,
/// HOL plan Addendum A). Pure, so it is testable without a native fixture.
fn gguf_load_config(env: &crate::config::GgufEnvConfig, workers: usize) -> GgufConfig {
    GgufConfig {
        n_ctx: env.n_ctx,
        n_threads: crate::engine::gguf::threads::per_context_for_host(env.n_threads, workers),
        n_gpu_layers: env.n_gpu_layers,
        flash_attn: env.flash_attn,
        moe_experts: env.moe_experts,
        kv_type: env.kv_type,
        prefix_cache: env.prefix_cache,
        ..GgufConfig::default()
    }
}

/// Resolve and validate the backend a model file selects without reading model bytes
/// (sibling manifest, backend choice, unsupported/undescribed refusals). Shared by the
/// loader and the non-disruptive cold-switch preflight so both apply identical rules.
pub(crate) fn plan_backend(model_path: &Path) -> Result<BackendChoice, InferenceError> {
    let manifest = read_sibling_manifest(model_path)?;
    let choice = choose_backend(manifest);

    // Do not fall through to the GGUF loader just because a non-GGUF model
    // lacks the manifest required to describe its architecture/capability.
    if matches!(&choice, BackendChoice::GgufDefault)
        && model_path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("onnx") || ext.eq_ignore_ascii_case("safetensors")
            })
    {
        return Err(InferenceError::ModelError(
            "non-GGUF model requires a validated sibling manifest.json and a supported backend"
                .into(),
        ));
    }

    // Reject unsupported declarations before hashing; ONNX generation is not implemented.
    match &choice {
        BackendChoice::Unsupported(arch) => {
            return Err(InferenceError::ModelError(format!(
                "unsupported model backend: {arch:?}; GGUF text generation and ONNX embedding/classification are implemented paths"
            )));
        }
        BackendChoice::GgufManifest(m) => validate_gguf_manifest(m)?,
        BackendChoice::Onnx(m) => {
            plan_onnx_load(m)?;
        }
        BackendChoice::GgufDefault => {}
    }
    Ok(choice)
}

/// Load the backend a model file selects (model-specific or legacy sibling `manifest.json`,
/// via [`plan_backend`]). A manifest's `sha256` is verified BEFORE any backend reads the file;
/// a manifest-free GGUF gets the same regular-file custody without a digest. The path's file
/// identity is re-checked AFTER the by-path load; a different file object fails the load
/// (nothing registered, model dropped). Path-identity evidence, not proof of the loaded bytes.
/// Single-context (embedded) GGUF threads; see [`load_model_dispatch_for_workers`].
pub fn load_model_dispatch(
    model_path: &Path,
    model_id: &str,
) -> Result<Arc<dyn Model>, InferenceError> {
    load_model_dispatch_for_workers(model_path, model_id, 1)
}

/// [`load_model_dispatch`] for a model that `workers` concurrent contexts
/// will share: GGUF auto threads split across them (HOL plan Addendum A).
pub fn load_model_dispatch_for_workers(
    model_path: &Path,
    model_id: &str,
    workers: usize,
) -> Result<Arc<dyn Model>, InferenceError> {
    let choice = plan_backend(model_path)?;

    let hashed: Option<FileIdentity> = match &choice {
        BackendChoice::Onnx(m) | BackendChoice::GgufManifest(m) => {
            Some(verify_manifest_hash(model_path, m)?)
        }
        // No digest to verify, but the same regular-file custody: a
        // directory, FIFO, device or final symlink never reaches the backend.
        BackendChoice::GgufDefault => Some(custody_identity(model_path)?),
        BackendChoice::Unsupported(_) => None,
    };
    let model = match choice {
        BackendChoice::Onnx(m) => load_onnx_from_manifest(&m, model_path, &OnnxConfig::default()),
        BackendChoice::GgufManifest(_) | BackendChoice::GgufDefault => {
            // Both manifest-free and verified GGUF models use the same
            // configured loader, with no model-family-specific behavior.
            let env = crate::config::load_gguf_config().map_err(|e| {
                InferenceError::ModelError(format!("invalid GGUF configuration: {e}"))
            })?;
            let gguf = gguf_load_config(&env, workers);
            load_gguf_model(model_path, model_id, &gguf)
        }
        BackendChoice::Unsupported(_) => unreachable!("unsupported backend rejected before load"),
    }?;
    if let Some(identity) = hashed {
        check_identity_unchanged(model_path, &identity)?;
    }
    Ok(model)
}

#[cfg(test)]
#[path = "backend_dispatch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "backend_dispatch_config_tests.rs"]
mod config_tests;
#[cfg(test)]
#[path = "backend_dispatch_custody_tests.rs"]
mod custody_tests;
