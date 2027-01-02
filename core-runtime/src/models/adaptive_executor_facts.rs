//! Live facts for one adaptive evaluation (sidecar of `adaptive_executor.rs`,
//! Section 4 Razor): artifact-set binding of the resident, per-tier evidence
//! by the daemon's own identities, and switch headroom.

use std::sync::Arc;

use crate::models::lifecycle::{ArtifactSetBinding, ModelBackend};

use super::{
    AdaptiveContext, BackendKind, EvidenceRecord, ExecutionTarget, ExecutorState, HardwareProfile,
    LiveIdentity, ModelHandle, ModelLifecycle, ModelSource,
};

/// Bind the resident's source to its tier's boot-verified inventory once,
/// through the preparer's re-verification (the daemon's loader), and record
/// it for exactly that handle. Any refusal leaves it unbound (no evidence).
/// A source that arrives already bound counts only if it is exactly this
/// tier's path, digest and inventory; otherwise it is evaluated unbound
/// (the record is unchanged unless the tier's own re-binding succeeds).
pub(super) async fn ensure_bound(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    id: &str,
    handle: ModelHandle,
    source: Option<ModelSource>,
) -> Option<ModelSource> {
    let mut source = source?;
    let tier = tier_of(ctx, id, &source);
    let prebound = source.artifact_set.is_some();
    if prebound {
        let tier_set = tier.as_ref().and_then(Option::as_ref);
        if tier_set == source.artifact_set.as_ref() {
            return Some(source);
        }
        source.artifact_set = None;
    }
    let first = state.begin_binding(handle);
    let Some(Some(binding)) = tier.filter(|_| first) else {
        if first && prebound {
            unbound_warning(id);
        }
        return Some(source);
    };
    let expected = binding.clone();
    let (prep, mut candidate) = (Arc::clone(&ctx.preparer), source.clone());
    let verified = tokio::task::spawn_blocking(move || {
        prep.rebind_artifact_set(&mut candidate, &binding)
            .map(|()| candidate)
    })
    .await;
    if let Ok(Ok(bound)) = verified {
        if bound.artifact_set.as_ref() == Some(&expected)
            && tier_of(ctx, id, &bound).is_some()
            && ctx.lifecycle.record_source(handle, bound.clone()).await
        {
            return Some(bound);
        }
    }
    unbound_warning(id);
    Some(source)
}

/// The boot-verified inventory (if any) of the policy tier named `id`;
/// `None` unless `source` is that tier's exact backend, path and digest.
fn tier_of(
    ctx: &AdaptiveContext,
    id: &str,
    source: &ModelSource,
) -> Option<Option<ArtifactSetBinding>> {
    let tiers = &ctx.loaded.policy.tiers;
    let index = tiers.iter().position(|tier| tier.id == id)?;
    let tier = &tiers[index];
    if source.backend != ModelBackend::Gguf
        || source.relative_path != tier.path
        || source.sha256 != tier.sha256
    {
        return None;
    }
    ctx.loaded.tier_sets.get(index).cloned()
}

fn unbound_warning(id: &str) {
    tracing::warn!(
        target: "gg_core::adaptive",
        model = %id,
        "resident is not bound to its tier's pinned artifact set; no evidence applies"
    );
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
                        tier_of(ctx, resident_id, source).is_some()
                            && set.is_some()
                            && source.artifact_set.as_ref() == set.as_ref()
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
