//! Direction and trigger of one adaptive step (#50 gap 6, #137; sidecar of
//! `adaptive_controller.rs`, Section 4 Razor). Pure.
//!
//! Precedence: a sustained host memory shortage steps one tier down before
//! any queue signal is read, whatever work is pending. If that step would
//! free no memory, the queue signals decide instead. Queue pressure steps
//! down; an idle queue with no other work steps up.

use std::time::Instant;

use super::memory_gate::low_step_down;
use super::plan::plan_target;
use super::{AdaptiveSelectionPolicy, AdaptiveSignals, AdaptiveState, Hold};
use super::{PlanningFacts, ResidentView};

/// What made the controller propose a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchTrigger {
    /// The matching queue was idle and nothing else was pending: a step up.
    QueueIdle,
    /// Queue depth or age reached the pressure threshold: a step down.
    QueuePressure,
    /// Host memory stayed below the operator's low mark: a step down.
    HostMemoryLow,
}

/// One proposed step between policy tiers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Step {
    pub(crate) current: usize,
    pub(crate) target: usize,
    pub(crate) trigger: SwitchTrigger,
}

/// The step this evaluation proposes from tier `current`, fully planned.
pub(super) fn choose(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: AdaptiveSignals,
    resident: ResidentView<'_>,
    facts: &PlanningFacts<'_>,
    current: usize,
) -> Result<Step, Hold> {
    let Some(low) = low_step_down(policy, &signals, resident.handle, current) else {
        return queue_step(policy, state, signals, resident, facts, current);
    };
    let step = Step {
        current,
        target: low?,
        trigger: SwitchTrigger::HostMemoryLow,
    };
    match plan_target(policy, resident, facts, &signals, step) {
        Ok(()) => Ok(step),
        // No pre-emption: a memory step that frees nothing leaves the
        // queue signals in charge; if they hold too, this is the reason.
        Err(Hold::NoMemoryGain) => queue_step(policy, state, signals, resident, facts, current)
            .map_err(|_| Hold::NoMemoryGain),
        Err(hold) => Err(hold),
    }
}

fn queue_step(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: AdaptiveSignals,
    resident: ResidentView<'_>,
    facts: &PlanningFacts<'_>,
    current: usize,
) -> Result<Step, Hold> {
    let deferred = state.deferred_for(resident.handle, signals.now, policy.window());
    let (target, trigger) = direction_explained(policy, signals, current, deferred)?;
    if trigger == SwitchTrigger::QueueIdle {
        keep_memory_slot(policy, state, signals.now)?;
    }
    let step = Step {
        current,
        target,
        trigger,
    };
    plan_target(policy, resident, facts, &signals, step)?;
    Ok(step)
}

/// With a host memory gate, an idle step up never takes the window's last
/// slot: it stays available for a memory step down.
fn keep_memory_slot(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    now: Instant,
) -> Result<(), Hold> {
    if policy.host_memory.is_none() {
        return Ok(());
    }
    let budget = usize::try_from(policy.max_switches_per_window).unwrap_or(usize::MAX);
    if state
        .attempts_within(now, policy.window())
        .saturating_add(1)
        >= budget
    {
        return Err(Hold::WindowBudget);
    }
    Ok(())
}

/// Queue signals only: the target tier and why.
pub(super) fn direction_explained(
    policy: &AdaptiveSelectionPolicy,
    signals: AdaptiveSignals,
    current: usize,
    deferred: bool,
) -> Result<(usize, SwitchTrigger), Hold> {
    let latency_pressure = signals.queue_depth > 0
        && policy
            .pressure_queue_wait_ms
            .is_some_and(|limit| signals.oldest_wait_ms >= limit);
    if signals.queue_depth >= policy.pressure_queue_depth || latency_pressure || deferred {
        let down = current.checked_sub(1).ok_or(Hold::AtBottomTier)?;
        return Ok((down, SwitchTrigger::QueuePressure));
    }
    if signals.queue_depth <= policy.idle_queue_depth {
        if signals.other_pending > 0 || signals.active_work > 0 {
            return Err(Hold::BusyOtherWork);
        }
        let up = current + 1;
        return if up < policy.tiers.len() {
            Ok((up, SwitchTrigger::QueueIdle))
        } else {
            Err(Hold::AtTopTier)
        };
    }
    Err(Hold::Steady)
}

/// The target tier alone, as the queue-signal tests read it.
#[cfg(test)]
pub(super) fn direction(
    policy: &AdaptiveSelectionPolicy,
    signals: AdaptiveSignals,
    current: usize,
    deferred: bool,
) -> Result<usize, Hold> {
    direction_explained(policy, signals, current, deferred).map(|(target, _)| target)
}

#[cfg(test)]
#[path = "adaptive_direction_tests.rs"]
mod tests;
