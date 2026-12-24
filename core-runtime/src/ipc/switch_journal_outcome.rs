//! Mapping a finished switch to its wire status (sidecar of
//! `switch_journal.rs`, Section 4 Razor). The status is a historical outcome,
//! never a readiness claim: `ready` is always false.

use super::MAX_DETAIL_CHARS;
use crate::ipc::protocol_switch_types::{ModelSwitchPhase, ModelSwitchStatusResponse};
use crate::ipc::protocol_typed::capability_name;
use crate::models::transition::{SwitchOutcome, SwitchRefusal, TargetProfile};

/// Write `outcome` into `status` (phase, handle, detail and target fields).
/// Only `loaded_unverified` carries B's handle, backend and capabilities.
pub(super) fn apply(status: &mut ModelSwitchStatusResponse, outcome: SwitchOutcome) {
    let (to_handle, target) = match &outcome {
        SwitchOutcome::Switched {
            to_handle, target, ..
        } => (Some(*to_handle), Some(target.clone())),
        _ => (None, None),
    };
    let (phase, detail) = phase_and_detail(outcome);
    status.phase = phase;
    status.to_handle = to_handle;
    status.detail = Some(detail);
    status.ready = false;
    status.to_backend = target
        .as_ref()
        .and_then(|t| t.backend)
        .map(|b| b.as_str().to_string());
    status.to_capabilities = target.as_ref().map(capability_names);
}

fn phase_and_detail(outcome: SwitchOutcome) -> (ModelSwitchPhase, String) {
    match outcome {
        SwitchOutcome::Switched { target, .. } => {
            (ModelSwitchPhase::LoadedUnverified, switched_detail(&target))
        }
        SwitchOutcome::Refused(refusal) => (ModelSwitchPhase::Refused, refusal_detail(&refusal)),
        // A historical outcome, not live state: A was closed and B was not
        // loaded, so no model serves until an explicit load (#153).
        SwitchOutcome::ReleasePending { pending, .. } => (
            ModelSwitchPhase::ReleasePending,
            safe_detail(&format!(
                "release wait expired with {pending} old model instance(s) still held; \
                 no model is serving (source unloaded, target not loaded); \
                 recover with an explicit model load after release"
            )),
        ),
        // B was not loaded; this is A's restored handle, not B's.
        SwitchOutcome::RolledBack {
            cause,
            restored_handle,
            ..
        } => (
            ModelSwitchPhase::RolledBackUnverified,
            safe_detail(&format!(
                "{cause}; source restored as handle {restored_handle} (not smoke-verified)"
            )),
        ),
        SwitchOutcome::RollbackFailed {
            cause,
            rollback_error,
            ..
        } => (
            ModelSwitchPhase::RollbackFailed,
            safe_detail(&format!("{cause}; rollback: {rollback_error}")),
        ),
        SwitchOutcome::Unknown { reason } => (ModelSwitchPhase::Unknown, safe_detail(&reason)),
    }
}

fn capability_names(target: &TargetProfile) -> Vec<String> {
    let names = target.capabilities.iter().map(|c| capability_name(*c));
    names.map(str::to_string).collect()
}

/// The target's backend and tasks, so a task change is never implicit.
fn switched_detail(target: &TargetProfile) -> String {
    let backend = target.backend.map_or("unknown", |b| b.as_str());
    let tasks = match capability_names(target).join(",") {
        joined if joined.is_empty() => "none".to_string(),
        joined => joined,
    };
    safe_detail(&format!(
        "registered; target backend {backend}; capabilities {tasks}; \
         task-specific inference readiness is not yet verified"
    ))
}

pub(super) fn safe_detail(s: &str) -> String {
    s.chars().take(MAX_DETAIL_CHARS).collect()
}

/// A refusal leaves the source serving; the drain timeout says so explicitly
/// because its wait expiring is otherwise easy to misread as the outage.
fn refusal_detail(refusal: &SwitchRefusal) -> String {
    match refusal {
        SwitchRefusal::DrainTimedOut { pending } => safe_detail(&format!(
            "release wait expired with {pending} in-flight request(s) still holding the source; \
             the switch was refused and the source is still serving under its original handle \
             (target not loaded); retry later or with a longer wait"
        )),
        other => safe_detail(&format!("{other:?}")),
    }
}
