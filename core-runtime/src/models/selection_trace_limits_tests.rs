use super::*;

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
    assert_eq!(
        plan.assessments[0].refusal,
        Some(CandidateRefusal::OverMemoryBudget)
    );
    let zero = BudgetFacts {
        max_total_memory: 0,
        ..budget
    };
    assert_eq!(
        trace_policy(&input, &["a"], Some(&zero)).max_model_memory_bytes,
        0
    );
    assert_eq!(
        trace_policy(&input, &["a"], None).max_model_memory_bytes,
        800
    );
}
