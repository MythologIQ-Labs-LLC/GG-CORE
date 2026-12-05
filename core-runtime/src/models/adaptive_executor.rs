//! One adaptive evaluation over the live lifecycle (#50 gap 6).
//!
//! Observes the single resident tier under the inspection lock order,
//! binds its pinned artifact set once (through the preparer's verified
//! re-binding), looks evidence up by the daemon's own identities only, asks
//! the pure controller, and executes a proposal solely through
//! `spawn_cold_switch` with an operator request (operator authority, drain
//! before unload, digest-pinned target, verified rollback). No lifecycle
//! inspection lock is held across the switch; the scheduler barrier is.
//! Every attempt is logged on target `gg_core::adaptive`
//! with `reason="adaptive"`: the IPC switch journal is keyed by client
//! operation IDs and has no reason field, so adaptive switches are not
//! journaled there.

use std::sync::Arc;
use std::time::Instant;

use super::adaptive_controller::{
    decide_explained, AdaptiveSignals, AdaptiveState, Decision, Hold, PlanningFacts, ResidentView,
};
use super::adaptive_policy::LoadedAdaptivePolicy;
use super::backend_capabilities::{BackendKind, ExecutionTarget, RuntimeBackendCapabilities};
use super::hardware_profile::HardwareProfile;
use super::lifecycle::{ModelLifecycle, ModelSource};
use super::registry::ModelHandle;
use super::selection_evidence::EvidenceRecord;
use super::selection_live_evidence::LiveIdentity;
use super::transition::{
    join_switch, spawn_cold_switch, ColdSwitchRequest, Preparer, SwitchOutcome,
};
use crate::engine::InferenceEngine;
use crate::scheduler::RequestQueue;

/// Everything one evaluation needs; identities are fixed at start.
pub(crate) struct AdaptiveContext {
    pub(crate) loaded: LoadedAdaptivePolicy,
    pub(crate) lifecycle: Arc<ModelLifecycle>,
    pub(crate) engine: Arc<InferenceEngine>,
    pub(crate) preparer: Arc<dyn Preparer>,
    pub(crate) compiled: Vec<RuntimeBackendCapabilities>,
    pub(crate) runtime_sha256: Option<String>,
    pub(crate) environment_sha256: Option<String>,
}

/// Controller memory plus the last attempted resident binding. Only one tier
/// can be observed at a time; obsolete model handles need not be retained.
pub(crate) struct ExecutorState {
    pub(crate) control: AdaptiveState,
    bind_attempted: Option<ModelHandle>,
}

impl ExecutorState {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            control: AdaptiveState::new(now),
            bind_attempted: None,
        }
    }

    /// Remember one exact instance, never its custody or verification outcome.
    fn begin_binding(&mut self, handle: ModelHandle) -> bool {
        if self.bind_attempted == Some(handle) {
            return false;
        }
        self.bind_attempted = Some(handle);
        true
    }
}

#[derive(Debug)]
pub(crate) enum StepOutcome {
    Held(Hold),
    Attempted {
        to_tier: usize,
        outcome: SwitchOutcome,
    },
}

/// Synthetic depth-only convenience for the existing model-free and real-model tests.
#[cfg(test)]
pub(crate) async fn adaptive_step(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    queue_depth: usize,
    now: Instant,
) -> StepOutcome {
    adaptive_step_signals(
        ctx,
        state,
        AdaptiveSignals {
            now,
            queue_depth,
            oldest_wait_ms: 0,
            other_pending: 0,
            active_work: 0,
        },
        None,
    )
    .await
}

/// Evaluate using a local scheduler snapshot. No client can supply this state.
pub(crate) async fn adaptive_step_signals(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    signals: AdaptiveSignals,
    queue: Option<&RequestQueue>,
) -> StepOutcome {
    let now = signals.now;
    let (id, handle, source) = match observe_resident(ctx).await {
        Ok(found) => found,
        Err(hold) => {
            state.control.observe_resident(None, now);
            return StepOutcome::Held(hold);
        }
    };
    state.control.observe_resident(Some(handle), now);
    let source = ensure_bound(ctx, state, &id, handle, source).await;
    let custody_verified = source.as_ref().is_some_and(ModelSource::identity_verified);
    let resident = ResidentView {
        model_id: &id,
        handle,
        custody_verified,
    };
    let evidence = tier_evidence(ctx, &id, source.as_ref());
    let hardware = switch_headroom(&ctx.lifecycle, &id).await;
    let facts = PlanningFacts {
        evidence: &evidence,
        hardware: &hardware,
        compiled: &ctx.compiled,
        budget_bytes: budget_bytes(&ctx.lifecycle),
        require_streaming: ctx.loaded.workload.is_streaming(),
    };
    let policy = &ctx.loaded.policy;
    match decide_explained(policy, &state.control, signals, resident, &facts) {
        Decision::Hold(hold) => StepOutcome::Held(hold),
        Decision::Switch { request, to_tier } => {
            let downshift = policy
                .tiers
                .iter()
                .position(|tier| tier.id == id)
                .is_some_and(|from| to_tier < from);
            let guard = if let Some(queue) = queue {
                match queue.try_adaptive_switch(&id, !downshift).await {
                    Some(guard)
                        if ctx
                            .lifecycle
                            .resource_limits()
                            .is_some_and(|limits| limits.current_concurrent() == 0) =>
                    {
                        Some(guard)
                    }
                    _ => {
                        if downshift {
                            state.control.defer_downshift(handle, now, policy.window());
                            return StepOutcome::Held(Hold::PendingPinnedWork);
                        }
                        return StepOutcome::Held(Hold::BusyOtherWork);
                    }
                }
            } else {
                None
            };
            state.control.record_attempt(now);
            let outcome = execute(ctx, request, &id, &policy.tiers[to_tier].id, guard).await;
            StepOutcome::Attempted { to_tier, outcome }
        }
    }
}

/// Only the existing coordinator: operator authority, then the switch task.
async fn execute(
    ctx: &AdaptiveContext,
    request: ColdSwitchRequest,
    from: &str,
    to: &str,
    guard: Option<tokio::sync::OwnedRwLockWriteGuard<()>>,
) -> SwitchOutcome {
    let Some(index) = ctx
        .loaded
        .policy
        .tiers
        .iter()
        .position(|tier| tier.id == to)
    else {
        return SwitchOutcome::Refused(super::transition::SwitchRefusal::Preflight(
            "adaptive target tier missing".into(),
        ));
    };
    let Some(binding) = ctx.loaded.tier_sets.get(index).cloned().flatten() else {
        return SwitchOutcome::Refused(super::transition::SwitchRefusal::Preflight(
            "adaptive target inventory missing".into(),
        ));
    };
    let tier = &ctx.loaded.policy.tiers[index];
    let prep = super::transition::adaptive_pinned_preparer(
        Arc::clone(&ctx.preparer),
        tier.path.clone(),
        tier.sha256.clone(),
        binding,
    );
    let lifecycle = Arc::clone(&ctx.lifecycle);
    let outcome = match spawn_cold_switch(lifecycle, prep, request) {
        Ok(task) => {
            // Keep queue custody in a detached owner even if the adaptive
            // loop is cancelled. The cold switch already owns its lifecycle
            // authority independently of the caller.
            let joined = tokio::spawn(async move {
                let _guard = guard;
                join_switch(task).await
            });
            joined.await.unwrap_or_else(|_| SwitchOutcome::Unknown {
                reason: "adaptive switch supervision failed".into(),
            })
        }
        Err(refusal) => SwitchOutcome::Refused(refusal),
    };
    tracing::info!(
        target: "gg_core::adaptive",
        reason = "adaptive",
        from,
        to,
        outcome = ?outcome,
        "adaptive cold switch attempted"
    );
    outcome
}

type Resident = (String, ModelHandle, Option<ModelSource>);

/// The one loaded tier, with the source recorded for exactly its handle.
async fn observe_resident(ctx: &AdaptiveContext) -> Result<Resident, Hold> {
    let tiers = &ctx.loaded.policy.tiers;
    let mut found = Vec::new();
    ctx.lifecycle
        .inspect_registered_models(&ctx.engine, |id, handle, _, source| {
            if tiers.iter().any(|tier| tier.id == id) {
                found.push((id.to_string(), handle, source.cloned()));
            }
        })
        .await;
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(Hold::NoResidentTier),
        (Some(_), Some(_)) => Err(Hold::AmbiguousResident),
    }
}

#[path = "adaptive_executor_facts.rs"]
mod facts;
use facts::{budget_bytes, ensure_bound, switch_headroom, tier_evidence};

#[cfg(all(test, feature = "gguf"))]
#[path = "adaptive_real_tests.rs"]
mod real_tests;

#[cfg(test)]
#[path = "adaptive_binding_memory_tests.rs"]
mod binding_memory_tests;
