//! Custody in the selection trace (#50): the snapshot's per-handle verified
//! source fact reaches the offer and every assessment, and grants nothing
//! else. Model-free; candidates are synthetic snapshot entries.

use std::sync::Arc;

use super::offers::offer_for;
use super::tests::{gguf, hardware, TEXT};
use super::*;
use crate::engine::InferenceEngine;
use crate::models::capability_snapshot::capability_snapshot;
use crate::models::model_selection_policy::CandidateRefusal;
use crate::models::{ModelLifecycle, ModelRegistry};

/// A real (empty) daemon snapshot whose `loaded` the test then fills.
async fn empty_snapshot() -> CapabilitySnapshot {
    let engine = Arc::new(InferenceEngine::new(4096));
    let lifecycle = ModelLifecycle::new(Arc::new(ModelRegistry::new()), Arc::clone(&engine));
    capability_snapshot(&lifecycle, &engine, true).await
}

#[test]
fn offer_carries_exactly_the_snapshot_custody_fact() {
    let path = ServingPath::new(TEXT, ExecutionTarget::Cpu);
    let embedded = gguf("embedded");
    assert!(!offer_for(&embedded, path).unwrap().custody_verified);
    let mut operator = gguf("operator");
    operator.custody_verified = true;
    let offer = offer_for(&operator, path).unwrap();
    assert!(offer.custody_verified);
    assert!(!offer.evidence_qualified, "custody is not qualification");
    assert!(!offer.serving_ready, "custody is not readiness");
}

#[tokio::test]
async fn assessments_report_custody_per_candidate_and_still_refuse() {
    let mut snap = empty_snapshot().await;
    let mut operator = gguf("operator");
    operator.custody_verified = true;
    snap.loaded = vec![gguf("embedded"), operator];
    let trace = selection_trace(&snap, &hardware(), &SelectionTraceInput::new(TEXT));
    let seen: Vec<_> = trace
        .assessments
        .iter()
        .map(|a| (a.model_id, a.custody_verified, a.refusal))
        .collect();
    let unqualified = Some(CandidateRefusal::Unqualified);
    assert_eq!(
        seen,
        vec![
            ("embedded", false, unqualified),
            ("operator", true, unqualified)
        ]
    );
    assert_eq!(
        trace.action,
        ModelAction::Refuse(PlanRefusal::NoEligibleModel)
    );
    let json = serde_json::to_value(&trace).expect("serialize");
    assert_eq!(json["assessments"][0]["custody_verified"], false);
    assert_eq!(json["assessments"][1]["custody_verified"], true);
    assert!(json["runtime_sha256"].is_null(), "set only by the handler");
}

#[tokio::test]
async fn snapshot_custody_is_not_on_the_capability_wire() {
    let mut snap = empty_snapshot().await;
    let mut operator = gguf("operator");
    operator.custody_verified = true;
    snap.loaded = vec![operator];
    let json = serde_json::to_value(&snap).expect("serialize");
    let entry = json["loaded"][0].as_object().expect("entry");
    assert!(!entry.contains_key("custody_verified"), "{entry:?}");
}
