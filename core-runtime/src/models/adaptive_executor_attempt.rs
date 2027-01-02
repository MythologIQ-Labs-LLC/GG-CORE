//! The guarded switch attempt of one adaptive evaluation (sidecar of
//! `adaptive_executor.rs`, Section 4 Razor). A proposal executes only with
//! the scheduler barrier held and no in-flight work, so under continuous
//! work on the resident no step down fires, memory-triggered or not.

use std::time::Instant;

use tokio::sync::OwnedRwLockWriteGuard;

use super::{execute, AdaptiveContext, ColdSwitchRequest, ExecutorState, Hold, ModelHandle};
use super::{Decision, StepOutcome, SwitchTrigger};
use crate::models::adaptive_policy::AdaptiveSelectionPolicy;
use crate::scheduler::RequestQueue;

/// A controller proposal on its way to the coordinator: the request, its
/// target tier and what triggered it.
type Proposal = (ColdSwitchRequest, usize, SwitchTrigger);

/// A hold is reported as it is; a proposal is attempted.
pub(super) async fn resolve(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    queue: Option<&RequestQueue>,
    resident: (&str, ModelHandle),
    decision: Decision,
    now: Instant,
) -> StepOutcome {
    match decision {
        Decision::Hold(hold) => StepOutcome::Held(hold),
        Decision::Switch {
            request,
            to_tier,
            trigger,
        } => {
            let proposal = (request, to_tier, trigger);
            attempt(ctx, state, queue, resident, proposal, now).await
        }
    }
}

/// Execute the proposal once the scheduler is quiet for it. A blocked
/// queue-pressure step down is deferred as before; a blocked memory step
/// down is not, so it is re-evaluated from the live streak and recovery
/// cancels it.
async fn attempt(
    ctx: &AdaptiveContext,
    state: &mut ExecutorState,
    queue: Option<&RequestQueue>,
    (id, handle): (&str, ModelHandle),
    (request, to_tier, trigger): Proposal,
    now: Instant,
) -> StepOutcome {
    let policy = &ctx.loaded.policy;
    let from = policy.tiers.iter().position(|tier| tier.id == id);
    let downshift = from.is_some_and(|from| to_tier < from);
    let guard = match queue {
        None => None,
        Some(queue) => match quiet_guard(ctx, queue, id, downshift).await {
            Some(guard) => Some(guard),
            None => {
                let hold = blocked(state, policy, handle, (downshift, trigger), now);
                return StepOutcome::Held(hold);
            }
        },
    };
    // The proposal's evidence was keyed to the boot-verified target set.
    // Carry that same set into the coordinator, never load a bare digest.
    let Some(preparer) = super::target_custody::for_target(ctx, to_tier) else {
        return StepOutcome::Held(Hold::MissingEvidence);
    };
    state.control.record_attempt(now);
    let to_id = &policy.tiers[to_tier].id;
    let outcome = execute(ctx, request, preparer, id, to_id, guard).await;
    let step = (from, to_tier, trigger);
    state.memory.after_attempt(policy, step, &outcome, now);
    StepOutcome::Attempted {
        to_tier,
        outcome,
        trigger,
    }
}

/// The scheduler is not quiet: a step up holds; a step down waits for the
/// pinned work, and only a queue-pressure one is remembered for later.
fn blocked(
    state: &mut ExecutorState,
    policy: &AdaptiveSelectionPolicy,
    handle: ModelHandle,
    (downshift, trigger): (bool, SwitchTrigger),
    now: Instant,
) -> Hold {
    if !downshift {
        return Hold::BusyOtherWork;
    }
    if trigger != SwitchTrigger::HostMemoryLow {
        state.control.defer_downshift(handle, now, policy.window());
    }
    Hold::PendingPinnedWork
}

/// The scheduler barrier, only with no pinned or in-flight work.
async fn quiet_guard(
    ctx: &AdaptiveContext,
    queue: &RequestQueue,
    id: &str,
    downshift: bool,
) -> Option<OwnedRwLockWriteGuard<()>> {
    let guard = queue.try_adaptive_switch(id, !downshift).await?;
    let limits = ctx.lifecycle.resource_limits();
    limits
        .is_some_and(|limits| limits.current_concurrent() == 0)
        .then_some(guard)
}
