//! Offers built from the daemon's own capability snapshot (sidecar of
//! `selection_trace.rs`, Section 4 Razor). Unproven facts stay unproven;
//! custody is the snapshot's per-handle verified-source fact.

use super::{
    CapabilitySnapshot, ExclusionReason, ExecutionTarget, InferenceTask, LoadedModelCapability,
    ModelOffer, ServingPath, TraceExclusion,
};

pub(super) fn daemon_offers(
    snapshot: &CapabilitySnapshot,
    task: InferenceTask,
) -> (Vec<ModelOffer<'_>>, Vec<TraceExclusion<'_>>) {
    let path = ServingPath::new(task, ExecutionTarget::Cpu);
    let mut offers = Vec::new();
    let mut excluded = Vec::new();
    for model in &snapshot.loaded {
        match offer_for(model, path) {
            Ok(offer) => offers.push(offer),
            Err(reason) => excluded.push(TraceExclusion {
                model_id: &model.model_id,
                reason,
            }),
        }
    }
    (offers, excluded)
}

/// One offer from snapshot facts. Unproven facts stay unproven.
pub(super) fn offer_for(
    model: &LoadedModelCapability,
    path: ServingPath,
) -> Result<ModelOffer<'_>, ExclusionReason> {
    let backend = model.backend.ok_or(ExclusionReason::UnknownBackend)?;
    if !model.paths.contains(&path) {
        return Err(ExclusionReason::TaskNotServed);
    }
    Ok(ModelOffer {
        model_id: &model.model_id,
        backend,
        task: path.task,
        target: path.target,
        evidence_qualified: false, // Global path qualification is not instance evidence.
        // A verified operator source recorded for exactly this handle.
        custody_verified: model.custody_verified,
        streaming_supported: false,
        quality_bps: None,
        p95_inference_ms: None,
        p95_cold_load_ms: None,
        resident_memory_bytes: None,
        working_memory_bytes: None,
        resident_handle: Some(model.handle_id),
        serving_ready: false,
    })
}
