//! Model-free `models select` argument, feature and reply handling (#50).

use super::*;
use crate::ipc::protocol::SelectionTraceResponse;

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn task_is_required_and_defaults_apply() {
    assert!(parse_select_args(&argv(&[])).is_err());
    let parsed = parse_select_args(&argv(&["--task", "embedding"])).expect("parse");
    assert_eq!(
        parsed.request,
        SelectionTraceRequest::new(InferenceTask::Embedding)
    );
    assert!(!parsed.json);
}

#[test]
fn every_flag_maps_to_the_request() {
    let parsed = parse_select_args(&argv(&[
        "--task",
        "text_generation",
        "--prefer-degraded",
        "require_ready_resident",
        "--require-streaming",
        "--allow",
        "a",
        "--allow",
        "b",
        "--json",
    ]))
    .expect("parse");
    let expected = SelectionTraceRequest::new(InferenceTask::TextGeneration)
        .with_preference(DegradedModelPreference::RequireReadyResident)
        .with_require_streaming(true)
        .with_allowed(vec!["a".into(), "b".into()]);
    assert_eq!(parsed.request, expected);
    assert!(parsed.json);
}

#[test]
fn bad_values_repeats_and_unknown_flags_are_usage_errors() {
    for args in [
        &["--task", "ner"][..],
        &["--task", "embedding", "--task", "embedding"],
        &["--task", "embedding", "--prefer-degraded", "whatever"],
        &["--task", "embedding", "--allow"],
        &["--task", "embedding", "--allow", ""],
        &["--task", "embedding", "--allow-cold-switch", "yes"],
        &["--task"],
    ] {
        assert!(parse_select_args(&argv(args)).is_err(), "{args:?}");
    }
}

#[test]
fn a_daemon_without_the_feature_is_refused_before_sending() {
    assert!(ensure_trace_feature(&[]).is_err());
    assert!(ensure_trace_feature(&["typed_inference_v1".into()]).is_err());
    assert!(ensure_trace_feature(&[SELECTION_TRACE_FEATURE.into()]).is_ok());
}

#[test]
fn replies_decode_to_the_trace_or_an_error() {
    let trace = serde_json::json!({ "action": { "refuse": "no_eligible_model" } });
    let ok = IpcMessage::SelectionTraceResponse(SelectionTraceResponse::new(trace.clone()));
    let decoded = decode_trace_reply(&encode_message(&ok).unwrap()).expect("trace");
    assert_eq!(decoded, trace);
    let refused = IpcMessage::Error {
        code: 401,
        message: "Not authenticated".into(),
    };
    assert!(decode_trace_reply(&encode_message(&refused).unwrap()).is_err());
    let other = IpcMessage::CapabilitiesRequest;
    assert!(decode_trace_reply(&encode_message(&other).unwrap()).is_err());
}

#[test]
fn summary_lists_assessments_and_exclusions() {
    let trace = serde_json::json!({
        "action": { "refuse": "no_eligible_model" },
        "assessments": [{ "model_id": "a", "refusal": "unqualified", "estimated_total_ms": null }],
        "excluded": [{ "model_id": "stub", "reason": "unknown_backend" }],
    });
    let text = format_trace(&trace);
    assert!(text.contains("advisory only"));
    assert!(text.contains("a") && text.contains("refused: unqualified"));
    assert!(text.contains("stub") && text.contains("excluded: unknown_backend"));
}
