//! Model-free selection trace cases (#50). Every "evidenced" offer below is
//! synthetic planner input, NOT a real model or platform qualification.

use super::*;
use crate::models::backend_capabilities::{
    BackendKind, RuntimeBackendCapabilities, CAPABILITY_SCHEMA_VERSION,
};
use crate::models::capability_snapshot::{HardwareFacts, OperatorConstraints};
use crate::models::model_selection_policy::CandidateRefusal;

const TEXT: InferenceTask = InferenceTask::TextGeneration;
const NO_ELIGIBLE: ModelAction<'static> = ModelAction::Refuse(PlanRefusal::NoEligibleModel);
const INVALID: ModelAction<'static> = ModelAction::Refuse(PlanRefusal::InvalidPolicy);
const PREFERENCES: [DegradedModelPreference; 3] = [
    DegradedModelPreference::FastestEligible,
    DegradedModelPreference::PreferReadyResident,
    DegradedModelPreference::RequireReadyResident,
];

fn catalog() -> Vec<RuntimeBackendCapabilities> {
    vec![RuntimeBackendCapabilities {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        backend: BackendKind::Gguf,
        model_formats: vec!["gguf".into()],
        compiled_paths: vec![ServingPath::new(TEXT, ExecutionTarget::Cpu)],
        supports_streaming: true,
        supports_kv_cache: true,
        qualified_paths: Vec::new(),
    }]
}

fn loaded(id: &str, backend: Option<BackendKind>, task: InferenceTask) -> LoadedModelCapability {
    LoadedModelCapability {
        model_id: id.into(),
        handle_id: 7,
        backend,
        paths: vec![ServingPath::new(task, ExecutionTarget::Cpu)],
        declared_only_paths: Vec::new(),
    }
}

fn snapshot(loaded: Vec<LoadedModelCapability>, budget: Option<usize>) -> CapabilitySnapshot {
    CapabilitySnapshot {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        runtime_version: "test".into(),
        compiled: catalog(),
        loaded,
        hardware: HardwareFacts {
            logical_cpus: 4,
            accelerators: None,
        },
        qualified: Vec::new(),
        operator: OperatorConstraints {
            offline_only: true,
            network_listener: false,
            auth_required: true,
            budget: budget.map(|max_total_memory| BudgetFacts {
                max_total_memory,
                per_call_ceiling: None,
            }),
        },
    }
}

/// A valid profile with a KNOWN headroom value that must never be emitted.
fn hardware() -> HardwareProfile {
    let mut profile = HardwareProfile::detect_local();
    profile.unreserved_ram_bytes = Some(1 << 40);
    profile
}

fn gguf(id: &str) -> LoadedModelCapability {
    loaded(id, Some(BackendKind::Gguf), TEXT)
}

#[test]
fn without_daemon_evidence_every_candidate_is_unqualified_and_refused() {
    let snap = snapshot(vec![gguf("a"), gguf("b")], Some(1 << 30));
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    assert_eq!(trace.assessments.len(), 2);
    for assessment in &trace.assessments {
        assert_eq!(assessment.refusal, Some(CandidateRefusal::Unqualified));
        assert_eq!(assessment.estimated_total_ms, None);
    }
    assert_eq!(trace.action, NO_ELIGIBLE);
    assert!(trace.advisory);
    assert!(!trace.cooldown_evaluated);
    assert_eq!(trace.evidence_source, "daemon_capability_snapshot");
    assert_eq!(trace.schema_version, SELECTION_TRACE_SCHEMA_VERSION);
}

#[test]
fn unknown_backend_and_unserved_task_are_excluded_with_reasons() {
    let snap = snapshot(
        vec![
            loaded("stub", None, TEXT),
            loaded(
                "embedder",
                Some(BackendKind::Onnx),
                InferenceTask::Embedding,
            ),
            gguf("gen"),
        ],
        None,
    );
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    let reasons: Vec<_> = trace
        .excluded
        .iter()
        .map(|e| (e.model_id, e.reason))
        .collect();
    assert_eq!(
        reasons,
        vec![
            ("stub", ExclusionReason::UnknownBackend),
            ("embedder", ExclusionReason::TaskNotServed),
        ]
    );
    assert_eq!(trace.assessments.len(), 1);
    assert_eq!(trace.assessments[0].model_id, "gen");
}

#[test]
fn no_models_and_no_allow_list_is_no_eligible_model() {
    let snap = snapshot(Vec::new(), None);
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    assert!(trace.assessments.is_empty());
    assert_eq!(trace.action, NO_ELIGIBLE);
}

#[test]
fn explicit_empty_allow_list_is_invalid_policy() {
    let snap = snapshot(vec![gguf("a")], None);
    let mut input = SelectionTraceInput::new(TEXT);
    input.allowed_model_ids = Some(Vec::new());
    let trace = selection_trace(&snap, &hardware(), &input);
    assert_eq!(trace.action, INVALID);
}

#[test]
fn zero_configured_budget_with_a_real_offer_fails_closed() {
    let snap = snapshot(vec![gguf("a")], Some(0));
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    assert_eq!(trace.action, INVALID);
}

#[test]
fn policy_defaults_come_from_budget_or_grant_nothing() {
    let input = SelectionTraceInput::new(TEXT);
    let budget = BudgetFacts {
        max_total_memory: 4096,
        per_call_ceiling: None,
    };
    let with_budget = trace_policy(&input, &["a"], Some(&budget));
    assert_eq!(with_budget.max_model_memory_bytes, 4096);
    assert_eq!(with_budget.quality_floor_bps, 0);
    assert_eq!(with_budget.max_estimated_total_ms, u64::MAX);
    assert_eq!(
        trace_policy(&input, &["a"], None).max_model_memory_bytes,
        u64::MAX
    );
    let mut host = input.clone();
    host.max_model_memory_bytes = Some(10);
    assert_eq!(
        trace_policy(&host, &["a"], Some(&budget)).max_model_memory_bytes,
        10
    );
    let fixed = trace_policy(&input, &["a"], None);
    assert!(!fixed.allow_resident_reroute && !fixed.allow_cold_switch);
    assert!(!fixed.allow_quality_escalation && !fixed.cooldown_active);
    assert_eq!(
        (fixed.current_model_id, fixed.pinned_model_id),
        (None, None)
    );
}

#[test]
fn hardware_reports_only_disclosed_facts() {
    let snap = snapshot(vec![gguf("a")], Some(1 << 30));
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    let json = serde_json::to_value(&trace).expect("serialize");
    let mut keys: Vec<&str> = json["hardware"]
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["cpu", "cuda", "logical_cpus", "metal"]);
    assert_eq!(json["hardware"]["cuda"], "unknown");
    assert_eq!(json["hardware"]["metal"], "unknown");
    let text = json.to_string();
    assert!(!text.contains("unreserved_ram_bytes") && !text.contains("cpu_architecture"));
}

fn evidenced(id: &'static str, resident: Option<u64>) -> ModelOffer<'static> {
    ModelOffer {
        model_id: id,
        backend: BackendKind::Gguf,
        task: TEXT,
        target: ExecutionTarget::Cpu,
        evidence_qualified: true,
        custody_verified: true,
        streaming_supported: true,
        quality_bps: Some(9_000),
        p95_inference_ms: Some(100),
        p95_cold_load_ms: Some(200),
        resident_memory_bytes: Some(500),
        working_memory_bytes: Some(200),
        resident_handle: resident,
        serving_ready: resident.is_some(),
    }
}

#[test]
fn fixed_policy_refuses_even_fully_evidenced_offers_under_every_preference() {
    let catalog = catalog();
    for offer in [evidenced("resident", Some(9)), evidenced("cold", None)] {
        for preference in PREFERENCES {
            let mut input = SelectionTraceInput::new(TEXT);
            input.preference = preference;
            let policy = trace_policy(&input, &["resident", "cold"], None);
            let offers = [offer.clone()];
            let plan = plan_with_catalog_hardware_and_preference(
                &offers,
                &policy,
                &catalog,
                &hardware(),
                preference,
            );
            assert_eq!(plan.assessments[0].refusal, None, "evidence path passed");
            assert!(matches!(plan.action, ModelAction::Refuse(_)), "{plan:?}");
            let action = serde_json::to_string(&plan.action).expect("serialize");
            for tag in [
                "use_resident",
                "propose_resident_reroute",
                "propose_cold_switch",
            ] {
                assert!(!action.contains(tag), "{action}");
            }
        }
    }
}

#[test]
fn host_memory_limit_can_tighten_but_never_expand_local_budget() {
    let mut input = SelectionTraceInput::new(TEXT);
    input.max_model_memory_bytes = Some(800);
    let budget = BudgetFacts {
        max_total_memory: 600,
        per_call_ceiling: None,
    };
    let policy = trace_policy(&input, &["a"], Some(&budget));
    assert_eq!(policy.max_model_memory_bytes, 600);
    let plan = plan_with_catalog_hardware_and_preference(
        &[evidenced("a", Some(7))],
        &policy,
        &catalog(),
        &hardware(),
        input.preference,
    );
    assert_eq!(plan.assessments[0].refusal, Some(CandidateRefusal::OverMemoryBudget));
    let zero = BudgetFacts { max_total_memory: 0, ..budget };
    assert_eq!(trace_policy(&input, &["a"], Some(&zero)).max_model_memory_bytes, 0);
    assert_eq!(trace_policy(&input, &["a"], None).max_model_memory_bytes, 800);
}
