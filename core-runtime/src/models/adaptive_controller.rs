//! Pure adaptive tier controller (#50 gap 6). No I/O, no clock, no locks:
//! the caller supplies the time, trusted local signals, the resident tier
//! and the evidence. The output is at most one operator cold-switch request
//! for the existing coordinator; the planner remains the eligibility gate.
//!
//! Direction comes only from the scheduler queue depth (a trusted local
//! signal): at or above `pressure_queue_depth` step one tier down, at or
//! below `idle_queue_depth` step one tier up, otherwise hold. Dwell,
//! cooldown and a per-window attempt budget prevent flapping.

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

/// Anti-flap memory: when the current tier was entered, and recent attempts.
#[derive(Debug, Clone)]
pub(crate) struct AdaptiveState {
    entered: Instant,
    attempts: VecDeque<Instant>,
}

impl AdaptiveState {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            entered: now,
            attempts: VecDeque::new(),
        }
    }

    /// Any attempt (whatever its outcome) restarts dwell and counts toward
    /// the cooldown and the window budget.
    pub(crate) fn record_attempt(&mut self, now: Instant) {
        self.entered = now;
        if self.attempts.len() == MAX_REMEMBERED_ATTEMPTS {
            self.attempts.pop_front();
        }
        self.attempts.push_back(now);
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

/// At most one cold-switch request; `None` means hold. Production callers
/// use [`decide_explained`]; this is the reason-free view its tests check.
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
        let target = direction(policy, signals.queue_depth, current)?;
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
    depth: usize,
    current: usize,
) -> Result<usize, Hold> {
    if depth >= policy.pressure_queue_depth {
        return current.checked_sub(1).ok_or(Hold::AtBottomTier);
    }
    if depth <= policy.idle_queue_depth {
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
