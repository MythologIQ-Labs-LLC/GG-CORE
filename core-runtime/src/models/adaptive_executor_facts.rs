//! Live facts for one adaptive evaluation (sidecar of `adaptive_executor.rs`,
//! Section 4 Razor): artifact-set binding of the resident, per-tier evidence
//! by the daemon's own identities, and switch headroom.

use std::sync::Arc;

use crate::models::lifecycle::ModelBackend;

use super::{
    AdaptiveContext, BackendKind, EvidenceRecord, ExecutionTarget, ExecutorState, HardwareProfile,
    LiveIdentity, ModelHandle, ModelLifecycle, ModelSource,
};

/// Bind the resident's source to its tier's boot-verified inventory once,
/// through the preparer's re-verification (the daemon's loader), and record
/// it for exactly that handle. Any refusal leaves it unbound (no evidence).
pub(super) async fn ensure_bound(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    id: &str,
    handle: ModelHandle,
    source: Option<ModelSource>,
) -> Option<ModelSource> {
    let source = source?;
    let tiers = &ctx.loaded.policy.tiers;
    let Some(index) = tiers.iter().position(|tier| tier.id == id) else {
        return Some(source);
    };
    let Some(binding) = ctx.loaded.tier_sets[index].clone() else {
        return Some(source);
    };
    if source.backend != ModelBackend::Gguf
        || source.relative_path != tiers[index].path
        || source.sha256 != tiers[index].sha256
        || source.artifact_set.is_some()
        || !state.begin_binding(handle)
    {
        return Some(source);
    }
    let (prep, mut candidate) = (Arc::clone(&ctx.preparer), source.clone());
    let verified = tokio::task::spawn_blocking(move || {
        prep.rebind_artifact_set(&mut candidate, &binding)
            .map(|()| candidate)
    })
    .await;
    if let Ok(Ok(bound)) = verified {
        if ctx.lifecycle.record_source(handle, bound.clone()).await {
            return Some(bound);
        }
    }
    tracing::warn!(
        target: "gg_core::adaptive",
        model = %id,
        "resident tier is not bound to its pinned artifact set; no evidence applies"
    );
    Some(source)
}

/// Evidence per tier (aligned with the policy): the resident by its own
/// bound artifact set, every other tier by its boot-verified inventory, and
/// all by this daemon's runtime and environment digests.
pub(super) fn tier_evidence<'c>(
    ctx: &'c AdaptiveContext,
    resident_id: &str,
    source: Option<&ModelSource>,
) -> Vec<Option<&'c EvidenceRecord>> {
    let loaded = &ctx.loaded;
    loaded
        .policy
        .tiers
        .iter()
        .zip(&loaded.tier_sets)
        .map(|(tier, set)| {
            let artifact_set_sha256 = if tier.id == resident_id {
                source
                    .filter(|source| {
                        source.backend == ModelBackend::Gguf
                            && source.relative_path == tier.path
                            && source.sha256 == tier.sha256
                            && set.as_ref().is_some_and(|binding| {
                                source.artifact_set_sha256() == Some(binding.sha256.as_str())
                            })
                    })
                    .and_then(ModelSource::artifact_set_sha256)
            } else {
                set.as_ref().map(|binding| binding.sha256.as_str())
            };
            let live = LiveIdentity {
                artifact_set_sha256,
                runtime_sha256: ctx.runtime_sha256.as_deref(),
                environment_sha256: ctx.environment_sha256.as_deref(),
            };
            let (gguf, cpu) = (BackendKind::Gguf, ExecutionTarget::Cpu);
            loaded
                .catalog
                .lookup_live(&live, &loaded.workload, gguf, cpu)
        })
        .collect()
}

/// Admission headroom once the resident's bytes return (the coordinator
/// releases A before loading B); unknown without configured limits.
pub(super) async fn switch_headroom(
    lifecycle: &ModelLifecycle,
    resident_id: &str,
) -> HardwareProfile {
    let mut hardware = HardwareProfile::detect_with_limits(lifecycle.resource_limits());
    let charged = lifecycle.charged_bytes(resident_id).await;
    let returned = u64::try_from(charged).unwrap_or(u64::MAX);
    hardware.unreserved_ram_bytes = hardware
        .unreserved_ram_bytes
        .map(|free| free.saturating_add(returned));
    hardware
}

/// The configured total budget (`u64::MAX` when none is configured).
pub(super) fn budget_bytes(lifecycle: &ModelLifecycle) -> u64 {
    lifecycle.resource_limits().map_or(u64::MAX, |limits| {
        u64::try_from(limits.max_total_memory()).unwrap_or(u64::MAX)
    })
}
