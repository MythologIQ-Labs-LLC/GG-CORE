//! Planner gate and request construction for the adaptive controller
//! (sidecar of `adaptive_controller.rs`, Section 4 Razor).
//!
//! Both tiers are offered from their evidence records. The incumbent is never
//! claimed ready (registration is not readiness), so it can only serve as the
//! quality baseline; the target must pass every planner check (qualification,
//! custody, task/target, compiled path, quality floor, memory and headroom).
//! A step up raises the floor to the target's measured quality and is the only
//! case that consents to quality escalation; a step down must meet the
//! operator's minimum p95 improvement and optional cold-load payback gate.

use super::{
    plan_with_catalog_hardware_and_preference, AdaptiveSelectionPolicy, ColdSwitchRequest,
    DegradedModelPreference, EvidenceRecord, ExecutionTarget, Hold, ModelAction, ModelOffer,
    PlanningFacts, ResidentView, SelectionPolicy,
};

/// Custody of the target is the operator pin enforced at load: bytes with
/// another digest are refused before any backend reads them.
pub(super) fn plan_target(
    policy: &AdaptiveSelectionPolicy,
    resident: ResidentView<'_>,
    facts: &PlanningFacts<'_>,
    current: usize,
    target: usize,
) -> Result<(), Hold> {
    let evidence = |tier: usize| facts.evidence.get(tier).copied().flatten();
    let (Some(now), Some(next)) = (evidence(current), evidence(target)) else {
        return Err(Hold::MissingEvidence);
    };
    let up = target > current;
    check_gain(policy, now, next, up)?;
    if policy
        .max_candidate_p95_ms
        .is_some_and(|cap| next.p95_inference_ms > cap)
    {
        return Err(Hold::CandidateLatency);
    };
    let (from_id, to_id) = (
        policy.tiers[current].id.as_str(),
        policy.tiers[target].id.as_str(),
    );
    let handle = Some(resident.handle.id());
    let offers = [
        offer(from_id, now, resident.custody_verified, handle),
        offer(to_id, next, true, None),
    ];
    let allowed = [from_id, to_id];
    let floor = if up {
        policy.quality_floor_bps.max(next.quality_bps)
    } else {
        policy.quality_floor_bps
    };
    let mut selection = selection(policy, &allowed, from_id, floor, up, facts.budget_bytes);
    selection.require_streaming = facts.require_streaming;
    let preference = DegradedModelPreference::FastestEligible;
    let (compiled, hardware) = (facts.compiled, facts.hardware);
    let plan = plan_with_catalog_hardware_and_preference(
        &offers, &selection, compiled, hardware, preference,
    );
    match plan.action {
        ModelAction::ProposeColdSwitch { model_id, .. } if model_id == to_id => Ok(()),
        other => Err(Hold::Planner(format!("{other:?}"))),
    }
}

/// A step up must gain measured quality; a step down must gain the
/// operator's minimum relative p95.
fn check_gain(
    policy: &AdaptiveSelectionPolicy,
    now: &EvidenceRecord,
    next: &EvidenceRecord,
    up: bool,
) -> Result<(), Hold> {
    if up && next.quality_bps <= now.quality_bps {
        return Err(Hold::NoQualityGain);
    }
    let faster = improves(
        now.p95_inference_ms,
        next.p95_inference_ms,
        policy.min_improvement_bps,
    );
    if !up {
        if !faster {
            return Err(Hold::BelowImprovement);
        }
        if let Some(horizon) = policy.downshift_cost_horizon_requests {
            check_cold_load_gain(now, next, horizon, policy.min_improvement_bps)?;
        }
    }
    Ok(())
}

/// Compare component-cost estimates, never claim a measured aggregate p95.
/// The horizon is an operator assumption, not live queued work or a promise
/// of subsequent requests. The existing lifecycle/admission gates still apply.
fn check_cold_load_gain(
    now: &EvidenceRecord,
    next: &EvidenceRecord,
    horizon: u16,
    minimum_bps: u16,
) -> Result<(), Hold> {
    let load = next
        .p95_cold_load_ms
        .filter(|ms| *ms > 0)
        .ok_or(Hold::MissingEvidence)?;
    let n = u128::from(horizon);
    let incumbent = u128::from(now.p95_inference_ms) * n;
    let candidate = u128::from(next.p95_inference_ms) * n + u128::from(load);
    if candidate >= incumbent
        || (incumbent - candidate) * 10_000 < incumbent * u128::from(minimum_bps)
    {
        return Err(Hold::TransitionCost);
    }
    Ok(())
}

fn selection<'p>(
    policy: &AdaptiveSelectionPolicy,
    allowed: &'p [&'p str],
    current: &'p str,
    floor: u16,
    escalate: bool,
    budget_bytes: u64,
) -> SelectionPolicy<'p> {
    SelectionPolicy {
        allowed_model_ids: allowed,
        pinned_model_id: None,
        task: policy.task,
        target: ExecutionTarget::Cpu,
        require_streaming: false,
        quality_floor_bps: floor,
        max_model_memory_bytes: budget_bytes,
        max_estimated_total_ms: u64::MAX,
        current_model_id: Some(current),
        allow_resident_reroute: false,
        allow_cold_switch: true,
        allow_quality_escalation: escalate,
        cooldown_active: false,
        min_improvement_bps: 0,
    }
}

/// `next` is faster than `now` by at least `bps` of `now`.
fn improves(now: u64, next: u64, bps: u16) -> bool {
    next < now && u128::from(now - next) * 10_000 >= u128::from(now) * u128::from(bps)
}

fn offer<'a>(
    id: &'a str,
    record: &EvidenceRecord,
    custody: bool,
    handle: Option<u64>,
) -> ModelOffer<'a> {
    ModelOffer {
        model_id: id,
        backend: record.key.backend,
        task: record.key.task,
        target: record.key.target,
        evidence_qualified: true,
        custody_verified: custody,
        streaming_supported: record.streaming_supported,
        quality_bps: Some(record.quality_bps),
        p95_inference_ms: Some(record.p95_inference_ms),
        p95_cold_load_ms: record.p95_cold_load_ms,
        resident_memory_bytes: Some(record.resident_memory_bytes),
        working_memory_bytes: Some(record.working_memory_bytes),
        resident_handle: handle,
        serving_ready: false,
    }
}

/// The production operator request (drain before unload) for tier `to`,
/// bound to the tier's pinned digest.
pub(super) fn request_for(
    policy: &AdaptiveSelectionPolicy,
    resident: ResidentView<'_>,
    to: usize,
) -> ColdSwitchRequest {
    let tier = &policy.tiers[to];
    ColdSwitchRequest::operator(
        resident.model_id.to_string(),
        resident.handle,
        tier.path.clone(),
        tier.id.clone(),
        policy.release_wait(),
    )
    .expecting_target_sha256(tier.sha256.clone())
}
