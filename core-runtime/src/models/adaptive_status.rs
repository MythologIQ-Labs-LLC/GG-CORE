//! Read-only adaptive tier selection status (#50 gap 6) for authenticated
//! IPC (`adaptive_status_request`). The daemon's single evaluation loop
//! publishes here after every step; readers get a copy. Nothing here can
//! start, stop or steer a switch, and no paths, digests or evidence are
//! kept: tier IDs, a decision reason, the last switch outcome and timing.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::super::adaptive_controller::Hold;
use super::super::adaptive_executor::{AdaptiveContext, StepOutcome};
use super::super::load_cause::LoadCause;
use super::super::transition::SwitchOutcome;

/// The most recent adaptive switch attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastSwitch {
    /// Tier ID the attempt targeted.
    pub to_tier: String,
    /// `loaded_unverified`, `refused`, `release_pending`,
    /// `rolled_back_unverified`, `rollback_failed` or `unknown`.
    pub outcome: String,
    /// Wall-clock time of the attempt (Unix milliseconds).
    pub at_unix_ms: u64,
}

/// A point-in-time copy of the adaptive status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdaptiveStatusSnapshot {
    /// The evaluation loop runs (policy loaded with `"enabled": true`).
    pub enabled: bool,
    /// Policy tier IDs, lowest first (empty without a policy).
    pub tiers: Vec<String>,
    /// The single resident tier at the last evaluation, if exactly one.
    pub current_tier: Option<String>,
    /// Hold reason (`steady`, `cooldown`, ...) or `switch_attempted`.
    pub last_decision: Option<String>,
    pub last_switch: Option<LastSwitch>,
    /// Time left before the controller's cooldown permits another attempt.
    pub cooldown_remaining_ms: u64,
}

/// Closed diagnostic category of the last attempt's target failure (#137
/// R3), kept for `rolled_back_unverified` and `rollback_failed` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastSwitchCause {
    /// The target's bytes failed the actual digest comparison.
    TargetHashMismatch,
    /// The target failed for another or an unattributed reason.
    Unknown,
}

struct State {
    snapshot: AdaptiveStatusSnapshot,
    cooldown: Duration,
    last_attempt: Option<Instant>,
    /// Written with `snapshot.last_switch`, under the same lock.
    cause: Option<LastSwitchCause>,
}

/// Shared, lock-protected adaptive status.
pub struct AdaptiveStatusCell {
    state: Mutex<Option<State>>,
}

impl Default for AdaptiveStatusCell {
    fn default() -> Self {
        Self::new()
    }
}

impl AdaptiveStatusCell {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }

    /// A loaded policy: its tier IDs, cooldown and whether the loop runs.
    pub(crate) fn configure(&self, enabled: bool, tiers: Vec<String>, cooldown: Duration) {
        let snapshot = AdaptiveStatusSnapshot {
            enabled,
            tiers,
            ..AdaptiveStatusSnapshot::default()
        };
        *self.lock() = Some(State {
            snapshot,
            cooldown,
            last_attempt: None,
            cause: None,
        });
    }

    /// No policy: the status reads disabled with no tiers.
    pub(crate) fn clear(&self) {
        *self.lock() = None;
    }

    /// Record one evaluation at `now` and the tier resident after it.
    pub(crate) fn record_step(&self, step: &StepOutcome, resident: Option<String>, now: Instant) {
        let mut guard = self.lock();
        let Some(state) = guard.as_mut() else {
            return;
        };
        state.snapshot.current_tier = resident;
        let decision = match step {
            StepOutcome::Held(hold) => hold_reason(hold),
            StepOutcome::Attempted { to_tier, outcome } => {
                state.last_attempt = Some(now);
                state.cause = switch_cause(outcome);
                state.snapshot.last_switch = Some(LastSwitch {
                    to_tier: state
                        .snapshot
                        .tiers
                        .get(*to_tier)
                        .cloned()
                        .unwrap_or_default(),
                    outcome: outcome_name(outcome).into(),
                    at_unix_ms: unix_ms(),
                });
                "switch_attempted"
            }
        };
        state.snapshot.last_decision = Some(decision.into());
    }

    /// The status at `now`; never configured reads disabled, no tiers.
    pub fn snapshot(&self, now: Instant) -> AdaptiveStatusSnapshot {
        self.snapshot_with_cause(now).0
    }

    /// The status and the last attempt's cause, read in one acquisition so
    /// a concurrent attempt can never pair one attempt with another's cause.
    pub(crate) fn snapshot_with_cause(
        &self,
        now: Instant,
    ) -> (AdaptiveStatusSnapshot, Option<LastSwitchCause>) {
        let guard = self.lock();
        let Some(state) = guard.as_ref() else {
            return (AdaptiveStatusSnapshot::default(), None);
        };
        let mut snapshot = state.snapshot.clone();
        snapshot.cooldown_remaining_ms = state
            .last_attempt
            .map_or(0, |at| remaining_ms(state.cooldown, at, now));
        (snapshot, state.cause)
    }

    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static DAEMON_STATUS: AdaptiveStatusCell = AdaptiveStatusCell::new();

/// The process's adaptive status (one evaluation loop per daemon).
pub fn daemon_status() -> &'static AdaptiveStatusCell {
    &DAEMON_STATUS
}

fn remaining_ms(cooldown: Duration, at: Instant, now: Instant) -> u64 {
    let left = cooldown.saturating_sub(now.saturating_duration_since(at));
    u64::try_from(left.as_millis()).unwrap_or(u64::MAX)
}

fn unix_ms() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// The tier resident at this moment, when exactly one policy tier is loaded.
pub(crate) async fn resident_tier(ctx: &AdaptiveContext) -> Option<String> {
    let tiers = &ctx.loaded.policy.tiers;
    let mut found = Vec::new();
    ctx.lifecycle
        .inspect_registered_models(&ctx.engine, |id, _, _, _| {
            if tiers.iter().any(|tier| tier.id == id) {
                found.push(id.to_string());
            }
        })
        .await;
    if found.len() == 1 {
        found.pop()
    } else {
        None
    }
}

fn hold_reason(hold: &Hold) -> &'static str {
    match hold {
        Hold::Disabled => "disabled",
        Hold::NoResidentTier => "no_resident_tier",
        Hold::AmbiguousResident => "ambiguous_resident",
        Hold::UnverifiedCustody => "unverified_custody",
        Hold::Dwell => "dwell",
        Hold::Cooldown => "cooldown",
        Hold::WindowBudget => "window_budget",
        Hold::Steady => "steady",
        Hold::AtTopTier => "at_top_tier",
        Hold::AtBottomTier => "at_bottom_tier",
        Hold::MissingEvidence => "missing_evidence",
        Hold::NoQualityGain => "no_quality_gain",
        Hold::BelowImprovement => "below_improvement",
        Hold::BusyOtherWork => "busy_other_work",
        Hold::CandidateLatency => "candidate_latency",
        Hold::PendingPinnedWork => "pending_pinned_work",
        Hold::Planner(_) => "planner",
    }
}

fn outcome_name(outcome: &SwitchOutcome) -> &'static str {
    match outcome {
        SwitchOutcome::Switched { .. } => "loaded_unverified",
        SwitchOutcome::Refused(_) => "refused",
        SwitchOutcome::ReleasePending { .. } => "release_pending",
        SwitchOutcome::RolledBack { .. } => "rolled_back_unverified",
        SwitchOutcome::RollbackFailed { .. } => "rollback_failed",
        SwitchOutcome::Unknown { .. } => "unknown",
    }
}

/// The target's category for a rollback outcome; nothing for any other.
fn switch_cause(outcome: &SwitchOutcome) -> Option<LastSwitchCause> {
    let kind = match outcome {
        SwitchOutcome::RolledBack { kind, .. } | SwitchOutcome::RollbackFailed { kind, .. } => kind,
        _ => return None,
    };
    Some(match kind {
        Some(LoadCause::DigestMismatch) => LastSwitchCause::TargetHashMismatch,
        None => LastSwitchCause::Unknown,
    })
}

#[cfg(test)]
#[path = "adaptive_status_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "adaptive_status_cause_tests.rs"]
mod cause_tests;
