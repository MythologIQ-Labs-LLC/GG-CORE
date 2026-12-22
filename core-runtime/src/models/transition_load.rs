//! Load-and-verify steps shared by operator loads, the switch and recovery.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;

use super::{Preparer, TargetProfile};
use crate::models::lifecycle::{ArtifactSetBinding, ModelLifecycle, ModelSource};
use crate::models::load_cause::{Caused, LoadCause};
use crate::models::model_ops::{register_prepared, LoadedModel, ModelOpError, PreparedModel};
use crate::models::registry::ModelHandle;

/// Why loading a model failed, and whether it was already registered.
pub(super) enum LoadFailure {
    /// Nothing was registered (path, manifest, hash, budget or backend).
    /// `kind` is the typed category from the actual digest comparison.
    Unregistered {
        cause: String,
        kind: Option<LoadCause>,
    },
    /// Registered, then failed the registration/readiness check (never a
    /// digest category: the bytes were already verified).
    Registered { handle: ModelHandle, cause: String },
}

/// Operator load (daemon preload, IPC): take the authority within `wait`,
/// prepare off the async runtime, register, and record the verified source
/// against exactly the registered handle.
pub(crate) async fn load_operated(
    lifecycle: &Arc<ModelLifecycle>,
    prep: &Arc<dyn Preparer>,
    path: &str,
    id: Option<String>,
    wait: Duration,
) -> Result<LoadedModel, ModelOpError> {
    let _authority = lifecycle
        .begin_operation_within(wait)
        .await
        .ok_or(ModelOpError::Busy)?;
    let (prepared, source) = prepare_blocking(lifecycle, prep, path, id, None, None)
        .await
        .map_err(|failed| failed.error)?;
    let loaded = register_prepared(lifecycle, prepared).await?;
    let handle = ModelHandle::new(loaded.handle_id);
    lifecycle.record_source(handle, source).await;
    Ok(loaded)
}

/// Prepare under `spawn_blocking`, register, record the verified source and
/// run the registration check. Returns the handle and the profile (backend
/// of the verified source, capabilities) of exactly the registered instance.
pub(super) async fn load_checked(
    lifecycle: &Arc<ModelLifecycle>,
    prep: &Arc<dyn Preparer>,
    path: &str,
    id: &str,
) -> Result<(ModelHandle, TargetProfile), LoadFailure> {
    load_checked_expecting(lifecycle, prep, path, id, None).await
}

/// [`load_checked`] that refuses, before any backend reads them, bytes whose
/// digest differs from `expected_sha256` (an operator-pinned target).
pub(super) async fn load_checked_expecting(
    lifecycle: &Arc<ModelLifecycle>,
    prep: &Arc<dyn Preparer>,
    path: &str,
    id: &str,
    expected_sha256: Option<&str>,
) -> Result<(ModelHandle, TargetProfile), LoadFailure> {
    let expected = expected_sha256.map(str::to_string);
    let (prepared, source) = prepare(lifecycle, prep, path, id, expected, None)
        .await
        .map_err(|failed| LoadFailure::Unregistered {
            cause: failed.error,
            kind: failed.cause,
        })?;
    let model = Arc::clone(&prepared.model);
    let loaded =
        register_prepared(lifecycle, prepared)
            .await
            .map_err(|e| LoadFailure::Unregistered {
                cause: e.to_string(),
                kind: None,
            })?;
    let handle = ModelHandle::new(loaded.handle_id);
    let target = TargetProfile {
        backend: Some(source.backend),
        capabilities: model.capabilities().to_vec(),
    };
    let recorded = lifecycle.record_source(handle, source).await;
    let ready = prep.verify_ready(&model);
    drop(model);
    match ready {
        Ok(()) if recorded && lifecycle.validate_handle(&handle).await => Ok((handle, target)),
        Ok(()) => Err(LoadFailure::Registered {
            handle,
            cause: "registration check failed".into(),
        }),
        Err(cause) => Err(LoadFailure::Registered { handle, cause }),
    }
}

/// The preparer's canonical load, off the async runtime (string errors with
/// their typed category).
/// With `rebind`, a pinned artifact set the earlier source carried is
/// re-verified against the reloaded source (recovery); a refusal drops the
/// binding (fail closed) but not the reload, whose bytes are digest-checked.
pub(super) async fn prepare(
    lifecycle: &ModelLifecycle,
    prep: &Arc<dyn Preparer>,
    path: &str,
    id: &str,
    expected_sha256: Option<String>,
    rebind: Option<ArtifactSetBinding>,
) -> Result<(PreparedModel, ModelSource), Caused<String>> {
    prepare_blocking(
        lifecycle,
        prep,
        path,
        Some(id.into()),
        expected_sha256,
        rebind,
    )
    .await
    .map_err(|failed| failed.map(|e| e.to_string()))
}

async fn prepare_blocking(
    lifecycle: &ModelLifecycle,
    prep: &Arc<dyn Preparer>,
    path: &str,
    id: Option<String>,
    expected_sha256: Option<String>,
    rebind: Option<ArtifactSetBinding>,
) -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
    let (p, limits, path) = (
        Arc::clone(prep),
        lifecycle.resource_limits().cloned(),
        path.to_string(),
    );
    spawn_blocking(
        move || -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
            let (prepared, mut source) =
                p.prepare_sourced_caused(&path, id, limits.as_ref(), expected_sha256.as_deref())?;
            if let Some(binding) = rebind {
                rebind_or_drop(p.as_ref(), &mut source, &binding);
            }
            Ok((prepared, source))
        },
    )
    .await
    .map_err(|e| Caused::from(ModelOpError::Backend(format!("load task failed: {e}"))))?
}

/// Re-verify `binding` for the reloaded `source`; on refusal the preparer
/// leaves the source unbound and the cause is logged (no paths or bytes).
fn rebind_or_drop(prep: &dyn Preparer, source: &mut ModelSource, binding: &ArtifactSetBinding) {
    if let Err(cause) = prep.rebind_artifact_set(source, binding) {
        source.artifact_set = None;
        tracing::warn!(
            target: "gg_core::models",
            %cause,
            "reloaded source is not re-bound to its pinned artifact set"
        );
    }
}
