//! Closed wire vocabularies of the adaptive status (sidecar of
//! `adaptive_status.rs`, Section 4 Razor): hold reasons, switch outcomes and
//! the rollback cause. Codes only; never an error text, path or digest.

use super::LastSwitchCause;
use crate::models::adaptive_controller::Hold;
use crate::models::load_cause::LoadCause;
use crate::models::transition::SwitchOutcome;

pub(super) fn hold_reason(hold: &Hold) -> &'static str {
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
        Hold::HostMemory => "host_memory",
        Hold::HostMemoryUnknown => "host_memory_unknown",
        Hold::DeviceMemory => "device_memory",
        Hold::DeviceMemoryUnknown => "device_memory_unknown",
        Hold::MemorySettling => "memory_settling",
        Hold::MemoryBackoff => "memory_backoff",
        Hold::NoMemoryGain => "no_memory_gain",
        Hold::Planner(_) => "planner",
    }
}

pub(super) fn outcome_name(outcome: &SwitchOutcome) -> &'static str {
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
pub(super) fn switch_cause(outcome: &SwitchOutcome) -> Option<LastSwitchCause> {
    let kind = match outcome {
        SwitchOutcome::RolledBack { kind, .. } | SwitchOutcome::RollbackFailed { kind, .. } => kind,
        _ => return None,
    };
    Some(match kind {
        Some(LoadCause::DigestMismatch) => LastSwitchCause::TargetHashMismatch,
        None => LastSwitchCause::Unknown,
    })
}
