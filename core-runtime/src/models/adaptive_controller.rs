//! Pure adaptive tier controller (#50 gap 6). No I/O, no clock, no locks:
//! the caller supplies the time, trusted local signals, the resident tier
//! and the evidence. The output is at most one operator cold-switch request
//! for the existing coordinator; the planner remains the eligibility gate.
//!
//! Direction comes from locally observed matching queue depth and optional
//! queue age; unrelated or in-flight work prevents idle escalation. Dwell,
//! cooldown and a per-window attempt budget prevent flapping. No prompt
//! content or caller-provided benchmark identity steers the controller.

use std::collections::VecDeque;
use std::time::Instant;

use super::adaptive_policy::AdaptiveSelectionPolicy;
use super::backend_capabilities::{ExecutionTarget, RuntimeBackendCapabilities};
use super::hardware_profile::HardwareProfile;
use super::model_selection_policy::{
    plan_with_catalog_hardware_and_preference, DegradedModelPreference, ModelAction, ModelOffer,
    SelectionPolicy,
};
use super::registry::ModelHandle;
use super::selection_evidence::EvidenceRecord;
use super::transition::ColdSwitchRequest;

const MAX_REMEMBERED_ATTEMPTS: usize = 256;

/// Anti-flap memory: exact resident observation, dwell and recent attempts.
#[derive(Debug, Clone)]
pub(crate) struct AdaptiveState {
    entered: Instant,
    observed: Option<ModelHandle>,
    attempts: VecDeque<Instant>,
    deferred: Option<(ModelHandle, Instant)>,
}

impl AdaptiveState {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            entered: now,
            observed: None,
            attempts: VecDeque::new(),
            deferred: None,
        }
    }

    /// Start a fresh dwell on the first observation of an exact model
    /// instance, including an operator reload of the same logical tier.
    /// Losing sight of a unique resident invalidates deferred pressure.
    /// Never clear the attempt history: operator activity cannot reset
    /// the controller's cooldown or per-window budget.
    pub(crate) fn observe_resident(&mut self, resident: Option<ModelHandle>, now: Instant) {
        if self.observed != resident {
            self.observed = resident;
            self.entered = now;
            self.deferred = None;
        }
    }

    /// Any attempt (whatever its outcome) restarts dwell and counts toward
    /// the cooldown and the window budget.
    pub(crate) fn record_attempt(&mut self, now: Instant) {
        self.entered = now;
        self.deferred = None;
        if self.attempts.len() == MAX_REMEMBERED_ATTEMPTS {
            self.attempts.pop_front();
        }
        self.attempts.push_back(now);
    }

    /// Retain pressure only for this exact resident and one policy window.
    pub(crate) fn defer_downshift(
        &mut self,
        handle: ModelHandle,
        now: Instant,
        window: std::time::Duration,
    ) {
        if !self.deferred_for(handle, now, window) {
            self.deferred = Some((handle, now));
        }
    }

    fn deferred_for(&self, handle: ModelHandle, now: Instant, window: std::time::Duration) -> bool {
        self.deferred
            .is_some_and(|(old, at)| old == handle && now.saturating_duration_since(at) < window)
    }

    fn last_attempt(&self) -> Option<Instant> {
        self.attempts.back().copied()
    }

    fn attempts_within(&self, now: Instant, window: std::time::Duration) -> usize {
        self.attempts
            .iter()
            .filter(|at| now.saturating_duration_since(**at) < window)
            .count()
    }
}

/// Trusted local signals at one evaluation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AdaptiveSignals {
    pub(crate) now: Instant,
    pub(crate) queue_depth: usize,
    pub(crate) oldest_wait_ms: u64,
    pub(crate) other_pending: usize,
    pub(crate) active_work: usize,
}

/// The single resident tier as the lifecycle observed it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResidentView<'a> {
    pub(crate) model_id: &'a str,
    pub(crate) handle: ModelHandle,
    pub(crate) custody_verified: bool,
}

/// Planning inputs; `evidence` is aligned with `policy.tiers`.
pub(crate) struct PlanningFacts<'a> {
    pub(crate) evidence: &'a [Option<&'a EvidenceRecord>],
    pub(crate) hardware: &'a HardwareProfile,
    pub(crate) compiled: &'a [RuntimeBackendCapabilities],
    pub(crate) budget_bytes: u64,
    pub(crate) require_streaming: bool,
}

/// Why no switch was proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hold {
    Disabled,
    NoResidentTier,
    AmbiguousResident,
    UnverifiedCustody,
    Dwell,
    Cooldown,
    WindowBudget,
    Steady,
    AtTopTier,
    AtBottomTier,
    MissingEvidence,
    NoQualityGain,
    BelowImprovement,
    TransitionCost,
    BusyOtherWork,
    CandidateLatency,
    PendingPinnedWork,
    Planner(String),
}

#[derive(Debug, Clone)]
pub(crate) enum Decision {
    Switch {
        request: ColdSwitchRequest,
        to_tier: usize,
    },
    Hold(Hold),
}

/// Reason-free test view of the production decision.
#[cfg(test)]
pub(crate) fn decide(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: AdaptiveSignals,
    resident: ResidentView<'_>,
    facts: &PlanningFacts<'_>,
) -> Option<ColdSwitchRequest> {
    match decide_explained(policy, state, signals, resident, facts) {
        Decision::Switch { request, .. } => Some(request),
        Decision::Hold(_) => None,
    }
}

/// At most one cold-switch request, with the reason for holding otherwise.
pub(crate) fn decide_explained(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: AdaptiveSignals,
    resident: ResidentView<'_>,
    facts: &PlanningFacts<'_>,
) -> Decision {
    let planned = gate(policy, state, signals, resident).and_then(|current| {
        let deferred = state.deferred_for(resident.handle, signals.now, policy.window());
        let target = direction(policy, signals, current, deferred)?;
        plan_target(policy, resident, facts, current, target)?;
        Ok(target)
    });
    match planned {
        Ok(to_tier) => Decision::Switch {
            request: request_for(policy, resident, to_tier),
            to_tier,
        },
        Err(hold) => Decision::Hold(hold),
    }
}

fn gate(
    policy: &AdaptiveSelectionPolicy,
    state: &AdaptiveState,
    signals: AdaptiveSignals,
    resident: ResidentView<'_>,
) -> Result<usize, Hold> {
    if !policy.enabled {
        return Err(Hold::Disabled);
    }
    let current = policy
        .tiers
        .iter()
        .position(|tier| tier.id == resident.model_id)
        .ok_or(Hold::NoResidentTier)?;
    if policy.require_custody && !resident.custody_verified {
        return Err(Hold::UnverifiedCustody);
    }
    let now = signals.now;
    if now.saturating_duration_since(state.entered) < policy.dwell() {
        return Err(Hold::Dwell);
    }
    if state
        .last_attempt()
        .is_some_and(|at| now.saturating_duration_since(at) < policy.cooldown())
    {
        return Err(Hold::Cooldown);
    }
    let budget = usize::try_from(policy.max_switches_per_window).unwrap_or(usize::MAX);
    if state.attempts_within(now, policy.window()) >= budget {
        return Err(Hold::WindowBudget);
    }
    Ok(current)
}

fn direction(
    policy: &AdaptiveSelectionPolicy,
    signals: AdaptiveSignals,
    current: usize,
    deferred: bool,
) -> Result<usize, Hold> {
    let latency_pressure = signals.queue_depth > 0
        && policy
            .pressure_queue_wait_ms
            .is_some_and(|limit| signals.oldest_wait_ms >= limit);
    if signals.queue_depth >= policy.pressure_queue_depth || latency_pressure || deferred {
        return current.checked_sub(1).ok_or(Hold::AtBottomTier);
    }
    if signals.queue_depth <= policy.idle_queue_depth {
        if signals.other_pending > 0 || signals.active_work > 0 {
            return Err(Hold::BusyOtherWork);
        }
        let up = current + 1;
        return if up < policy.tiers.len() {
            Ok(up)
        } else {
            Err(Hold::AtTopTier)
        };
    }
    Err(Hold::Steady)
}

#[path = "adaptive_controller_plan.rs"]
mod plan;
use plan::{plan_target, request_for};

#[cfg(test)]
#[path = "adaptive_controller_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "adaptive_controller_pressure_tests.rs"]
mod pressure_tests;
