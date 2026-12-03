//! Runtime-emitted, advisory model selection trace (#50).
//!
//! Runs the evidence-bound planner over the daemon's OWN capability snapshot
//! and hardware profile, and explains every candidate's outcome. The caller
//! supplies host policy only (task, preference, limits, allow-list), never
//! evidence: offers are built here from snapshot facts, and anything the
//! daemon cannot prove (quality, latency, custody, readiness) is `None` or
//! `false`, so the planner refuses instead of guessing.
//!
//! Strictly advisory: the policy fixes every authority flag to `false` and
//! names no current or pinned model, so the planner can only refuse or
//! explain. Nothing here loads, unloads, switches, reserves or executes.
//!
//! Output-only: every type is `Serialize` without `Deserialize`.
//! Disclosure: the trace reports only hardware facts already disclosed by
//! the capability snapshot plus constant target availability; it never
//! emits live budget headroom or the CPU architecture.

use serde::Serialize;

use super::backend_capabilities::{ExecutionTarget, InferenceTask, ServingPath};
use super::capability_snapshot::{BudgetFacts, CapabilitySnapshot, LoadedModelCapability};
use super::hardware_profile::{HardwareProfile, TargetAvailability};
use super::model_selection_policy::{
    plan_with_catalog_hardware_and_preference, CandidateAssessment, DegradedModelPreference,
    ModelAction, ModelOffer, ModelSelectionPlan, PlanRefusal, SelectionPolicy,
};

/// Version of the trace JSON shape, not the IPC protocol version.
pub const SELECTION_TRACE_SCHEMA_VERSION: u16 = 1;

/// Where offer facts come from. Never a client-supplied value.
const EVIDENCE_SOURCE: &str = "daemon_capability_snapshot";

/// Host policy for one trace. None of these fields is evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionTraceInput {
    pub task: InferenceTask,
    pub preference: DegradedModelPreference,
    pub require_streaming: bool,
    /// `None`: every offered (loaded, task-serving) model is in scope.
    pub allowed_model_ids: Option<Vec<String>>,
    pub quality_floor_bps: Option<u16>,
    pub max_model_memory_bytes: Option<u64>,
    pub max_estimated_total_ms: Option<u64>,
}

impl SelectionTraceInput {
    /// Defaults: fastest-eligible ranking, no streaming, no host limits.
    pub fn new(task: InferenceTask) -> Self {
        Self {
            task,
            preference: DegradedModelPreference::default(),
            require_streaming: false,
            allowed_model_ids: None,
            quality_floor_bps: None,
            max_model_memory_bytes: None,
            max_estimated_total_ms: None,
        }
    }
}

/// Why a loaded model never reached the planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExclusionReason {
    /// The snapshot found no known backend type (`backend: null`).
    UnknownBackend,
    /// The model's served paths do not include the requested task on CPU.
    TaskNotServed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct TraceExclusion<'s> {
    pub model_id: &'s str,
    pub reason: ExclusionReason,
}

/// Already-disclosed hardware facts only; no live headroom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct TraceHardware {
    pub logical_cpus: usize,
    pub cpu: TargetAvailability,
    pub cuda: TargetAvailability,
    pub metal: TargetAvailability,
}

/// The inspectable trace. `assessments` and `action` are the planner's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SelectionTrace<'s> {
    pub schema_version: u16,
    /// Always `true`: a trace is never authority to load, switch or run.
    pub advisory: bool,
    pub task: InferenceTask,
    pub target: ExecutionTarget,
    pub preference: DegradedModelPreference,
    /// Always `false`: no trusted switch-cooldown state is consulted.
    pub cooldown_evaluated: bool,
    pub evidence_source: &'static str,
    pub hardware: TraceHardware,
    pub excluded: Vec<TraceExclusion<'s>>,
    pub assessments: Vec<CandidateAssessment<'s>>,
    pub action: ModelAction<'s>,
}

/// Build the trace. `hardware` is the profile the planner judges against;
/// only its constant target availability is reported.
pub(crate) fn selection_trace<'s>(
    snapshot: &'s CapabilitySnapshot,
    hardware: &HardwareProfile,
    input: &SelectionTraceInput,
) -> SelectionTrace<'s> {
    let (offers, excluded) = daemon_offers(snapshot, input.task);
    let plan = plan_offers(snapshot, hardware, input, &offers);
    SelectionTrace {
        schema_version: SELECTION_TRACE_SCHEMA_VERSION,
        advisory: true,
        task: input.task,
        target: ExecutionTarget::Cpu,
        preference: input.preference,
        cooldown_evaluated: false,
        evidence_source: EVIDENCE_SOURCE,
        hardware: trace_hardware(snapshot, hardware),
        excluded,
        assessments: plan.assessments,
        action: plan.action,
    }
}

/// The fixed, authority-free policy. Every allow flag is `false` and no
/// current or pinned model is named, so the planner can only refuse.
pub(crate) fn trace_policy<'p>(
    input: &SelectionTraceInput,
    allowed: &'p [&'p str],
    budget: Option<&BudgetFacts>,
) -> SelectionPolicy<'p> {
    let budget_bytes = budget.map(|b| u64::try_from(b.max_total_memory).unwrap_or(u64::MAX));
    SelectionPolicy {
        allowed_model_ids: allowed,
        pinned_model_id: None,
        task: input.task,
        target: ExecutionTarget::Cpu,
        require_streaming: input.require_streaming,
        quality_floor_bps: input.quality_floor_bps.unwrap_or(0),
        max_model_memory_bytes: input
            .max_model_memory_bytes
            .unwrap_or(u64::MAX)
            .min(budget_bytes.unwrap_or(u64::MAX)),
        max_estimated_total_ms: input.max_estimated_total_ms.unwrap_or(u64::MAX),
        current_model_id: None,
        allow_resident_reroute: false,
        allow_cold_switch: false,
        allow_quality_escalation: false,
        cooldown_active: false,
        min_improvement_bps: 0,
    }
}

fn plan_offers<'s>(
    snapshot: &CapabilitySnapshot,
    hardware: &HardwareProfile,
    input: &SelectionTraceInput,
    offers: &[ModelOffer<'s>],
) -> ModelSelectionPlan<'s> {
    // No loaded candidate and no host allow-list: an empty derived list
    // would read as `invalid_policy`, which would misstate the cause.
    if offers.is_empty() && input.allowed_model_ids.is_none() {
        return ModelSelectionPlan {
            action: ModelAction::Refuse(PlanRefusal::NoEligibleModel),
            assessments: Vec::new(),
        };
    }
    let allowed: Vec<&str> = match &input.allowed_model_ids {
        Some(ids) => ids.iter().map(String::as_str).collect(),
        None => offers.iter().map(|offer| offer.model_id).collect(),
    };
    let budget = snapshot.operator.budget.as_ref();
    let policy = trace_policy(input, &allowed, budget);
    plan_with_catalog_hardware_and_preference(
        offers,
        &policy,
        &snapshot.compiled,
        hardware,
        input.preference,
    )
}

fn daemon_offers(
    snapshot: &CapabilitySnapshot,
    task: InferenceTask,
) -> (Vec<ModelOffer<'_>>, Vec<TraceExclusion<'_>>) {
    let path = ServingPath::new(task, ExecutionTarget::Cpu);
    let mut offers = Vec::new();
    let mut excluded = Vec::new();
    for model in &snapshot.loaded {
        match offer_for(snapshot, model, path) {
            Ok(offer) => offers.push(offer),
            Err(reason) => excluded.push(TraceExclusion {
                model_id: &model.model_id,
                reason,
            }),
        }
    }
    (offers, excluded)
}

/// One offer from snapshot facts. Unproven facts stay unproven.
fn offer_for<'s>(
    snapshot: &CapabilitySnapshot,
    model: &'s LoadedModelCapability,
    path: ServingPath,
) -> Result<ModelOffer<'s>, ExclusionReason> {
    let backend = model.backend.ok_or(ExclusionReason::UnknownBackend)?;
    if !model.paths.contains(&path) {
        return Err(ExclusionReason::TaskNotServed);
    }
    Ok(ModelOffer {
        model_id: &model.model_id,
        backend,
        task: path.task,
        target: path.target,
        evidence_qualified: snapshot.qualified.contains(&path),
        custody_verified: false,
        streaming_supported: false,
        quality_bps: None,
        p95_inference_ms: None,
        p95_cold_load_ms: None,
        resident_memory_bytes: None,
        working_memory_bytes: None,
        resident_handle: Some(model.handle_id),
        serving_ready: false,
    })
}

fn trace_hardware(snapshot: &CapabilitySnapshot, hardware: &HardwareProfile) -> TraceHardware {
    TraceHardware {
        logical_cpus: snapshot.hardware.logical_cpus,
        cpu: hardware.cpu,
        cuda: hardware.cuda,
        metal: hardware.metal,
    }
}

#[cfg(test)]
#[path = "selection_trace_tests.rs"]
mod tests;
