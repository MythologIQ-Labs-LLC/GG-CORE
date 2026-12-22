//! The admitted load sequence with its typed failure category (#137 R3).
//! Split from `model_ops.rs` (Section 4 razor). The public
//! [`prepare_model_with_spec`](super::prepare_model_with_spec) drops the
//! category; errors, ordering and reservations are unchanged.

use super::{admit_and_prepare, reserve_for_load, ModelOpError, PoolSpec, PreparedModel};
use super::{ModelLoader, PreparedReservation};
use crate::models::backend_dispatch::load_dispatch_caused;
use crate::models::load_cause::Caused;

/// File-size reservation, dispatch (`threads_split`), then admission for
/// `capacity` contexts, all before registration. Only a dispatch failure
/// can carry a category, and only from its digest comparison.
pub(crate) fn prepare_model_caused(
    loader: &ModelLoader,
    limits: Option<&crate::memory::ResourceLimits>,
    relative_path: &str,
    model_id: Option<String>,
    spec: PoolSpec,
) -> Result<PreparedModel, Caused<ModelOpError>> {
    let validated = loader
        .validate_path(relative_path)
        .map_err(ModelOpError::from)?;
    let metadata = loader
        .load_metadata(&validated)
        .map_err(ModelOpError::from)?;
    let id = model_id.unwrap_or_else(|| metadata.name.clone());
    let reservation = match limits {
        Some(limits) => Some(reserve_for_load(limits, metadata.size_bytes)?),
        None => None,
    };
    // No backend exists on failure; the pre-load reservation may simply drop.
    let model = load_dispatch_caused(validated.as_path(), &id, spec.threads_split)
        .map_err(|failed| failed.map(|e| ModelOpError::Backend(e.to_string())))?;
    let (model, reservation) = admit_and_prepare(model, limits, reservation, spec.capacity)?;

    let reservation = reservation.map(|guard| PreparedReservation::new(&model, guard));
    Ok(PreparedModel {
        model_id: id,
        metadata,
        model,
        reservation,
    })
}
