//! Reservation provenance at registration (#226 finding 2, plan v4 G / I2).
//!
//! A limits-bearing lifecycle registers a model only when every byte it
//! already holds was admitted against *its* limits before allocation:
//! - prepared slots must carry a [`crate::memory::SlotAdmission`] issued
//!   under exactly these limits (refuses the public unadmitted
//!   `GgufGenerator::load`, `load_unprepared` + `prepare_slots` outside the
//!   crate, and `prepare_model_with_spec(None, ..)`);
//! - a pre-load reservation must be charged to these same limits, or this
//!   lifecycle's budget would never see the model.
//!
//! Charging the budget *after* allocation is not admission: the refusal is
//! explicit, so the caller loads through `models::prepare_model_with_spec`
//! with the lifecycle's own limits.

use super::LifecycleError;
use crate::engine::Model;
use crate::memory::{ResidentGuard, ResourceLimits};

const UNADMITTED_SLOTS: &str = "model holds prepared GGUF contexts that were not reserved against this lifecycle's memory limits before allocation; load it through models::prepare_model_with_spec with the lifecycle's limits";
const FOREIGN_RESERVATION: &str =
    "model reservation is charged to different memory limits than this lifecycle's";

/// `Ok` when `model` (and its pre-load `guard`) may register under `limits`.
pub(super) fn check(
    limits: Option<&ResourceLimits>,
    model: Option<&dyn Model>,
    guard: Option<&ResidentGuard>,
) -> Result<(), LifecycleError> {
    let Some(limits) = limits else {
        return Ok(()); // unaccounted lifecycle: nothing to bypass
    };
    if model.is_some_and(|m| !m.slots_admitted_under(limits)) {
        return Err(LifecycleError::LoadFailed(UNADMITTED_SLOTS.into()));
    }
    if guard.is_some_and(|g| !g.belongs_to(limits)) {
        return Err(LifecycleError::LoadFailed(FOREIGN_RESERVATION.into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "lifecycle_provenance_tests.rs"]
mod tests;

#[cfg(all(test, feature = "gguf"))]
#[path = "lifecycle_provenance_real_tests.rs"]
mod real_tests;
