//! Authenticated operator mutation entry points for conservative cold switching.
//! Standalone embedded load/unload remain separately exposed; no public ABI change.

use std::sync::Arc;
use std::time::Duration;

use super::{pinned_preparer, unload_model, ArtifactPin, LoadedModel, ModelOpError};
use crate::models::{ModelLifecycle, ModelLoader};

/// Operator load: serialized authority and source identity checked by the
/// canonical preparer; the native backend loads off the async runtime.
pub async fn load_model_operated(
    lifecycle: &Arc<ModelLifecycle>,
    loader: &Arc<ModelLoader>,
    relative_path: &str,
    model_id: Option<String>,
    workers: usize,
    wait: Duration,
) -> Result<LoadedModel, ModelOpError> {
    let path = relative_path;
    load_model_operated_pinned(lifecycle, loader, path, model_id, workers, wait, None).await
}

/// [`load_model_operated`] with an optional operator artifact-set pin: with
/// `Some(pin)` the load is refused unless the pinned inventory verifies and
/// binds to exactly the loaded bytes (the binding is kept for recovery).
pub async fn load_model_operated_pinned(
    lifecycle: &Arc<ModelLifecycle>,
    loader: &Arc<ModelLoader>,
    relative_path: &str,
    model_id: Option<String>,
    workers: usize,
    wait: Duration,
    pin: Option<ArtifactPin>,
) -> Result<LoadedModel, ModelOpError> {
    use crate::models::transition::{load_operated, CanonicalPreparer, Preparer};
    let canonical: Arc<dyn Preparer> = Arc::new(CanonicalPreparer {
        loader: Arc::clone(loader),
        workers,
    });
    let prep = pinned_preparer(canonical, Arc::clone(loader), relative_path, pin);
    load_operated(lifecycle, &prep, relative_path, model_id, wait).await
}

/// Operator unload: serialize mutations and retain the #219 safe unload path.
pub async fn unload_model_operated(
    lifecycle: &Arc<ModelLifecycle>,
    model_id: &str,
    wait: Duration,
) -> Result<(), ModelOpError> {
    let _authority = lifecycle
        .begin_operation_within(wait)
        .await
        .ok_or(ModelOpError::Busy)?;
    unload_model(lifecycle, model_id).await
}
