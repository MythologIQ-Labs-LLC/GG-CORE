//! Model-free tests for the fail-closed, digest-pinned evidence catalog.

use super::*;
use crate::models::selection_workload::PinnedWorkload;
use serde_json::{json, Value};

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn fill(c: char) -> String {
    c.to_string().repeat(64)
}

fn key_json(workload_sha256: &str, task: &str) -> Value {
    json!({
        "artifact_set_sha256": fill('a'),
        "runtime_sha256": fill('b'),
        "environment_sha256": fill('c'),
        "workload_sha256": workload_sha256,
        "backend": "gguf",
        "task": task,
        "target": "cpu"
    })
}

fn record_json(key: Value) -> Value {
    json!({
        "key": key,
        "receipt_sha256": fill('e'),
        "quality_bps": 9000,
        "p95_inference_ms": 120,
        "p95_cold_load_ms": 2500,
        "resident_memory_bytes": 4096,
        "working_memory_bytes": 1024,
        "streaming_supported": true
    })
}

fn catalog_bytes(records: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({ "schema_version": 1, "records": records })).unwrap()
}

fn parse(bytes: &[u8]) -> Result<EvidenceCatalog, CatalogError> {
    EvidenceCatalog::from_pinned_bytes(bytes, &digest_of(bytes))
}

fn key(workload_sha256: &str, task: InferenceTask) -> EvidenceKey {
    EvidenceKey {
        artifact_set_sha256: fill('a'),
        runtime_sha256: fill('b'),
        environment_sha256: fill('c'),
        workload_sha256: workload_sha256.to_string(),
        backend: BackendKind::Gguf,
        task,
        target: ExecutionTarget::Cpu,
    }
}

/// A reviewed text-generation (or embedding) workload descriptor's bytes.
fn workload_bytes(task: &str, dataset: char) -> Vec<u8> {
    let mut value = json!({
        "schema_version": 1, "task": task, "mode": "unary",
        "dataset_sha256": fill(dataset), "rubric_sha256": fill('2'),
        "harness_sha256": fill('3'), "preprocessing_sha256": fill('4'),
        "execution_protocol_sha256": fill('5'),
        "max_input_bytes": 4096, "max_input_tokens": 1024,
        "concurrency": 1, "batch_size": 1, "context_tokens": 4096,
        "timeout_ms": 30000,
        "generation": { "max_tokens": 256, "temperature": 0.7, "top_p": 0.9, "top_k": 40 }
    });
    if task != "text_generation" {
        value["mode"] = json!("typed_single");
        value["generation"] = Value::Null;
    }
    serde_json::to_vec(&value).unwrap()
}

fn workload(task: &str, dataset: char) -> PinnedWorkload {
    let bytes = workload_bytes(task, dataset);
    PinnedWorkload::from_pinned_bytes(&bytes, &digest_of(&bytes)).unwrap()
}

#[test]
fn valid_catalog_parses_and_lookup_returns_exact_record() {
    let bytes = catalog_bytes(vec![record_json(key_json(&fill('d'), "text_generation"))]);
    let catalog = parse(&bytes).expect("valid catalog");
    assert_eq!(catalog.len(), 1);
    assert!(!catalog.is_empty());
    let record = catalog
        .lookup(&key(&fill('d'), InferenceTask::TextGeneration))
        .expect("exact key matches");
    assert_eq!(record.quality_bps, 9000);
    assert_eq!(record.p95_cold_load_ms, Some(2500));
    assert!(catalog
        .lookup(&key(&fill('d'), InferenceTask::Embedding))
        .is_none());
    let mut other_target = key(&fill('d'), InferenceTask::TextGeneration);
    other_target.target = ExecutionTarget::Cuda;
    assert!(catalog.lookup(&other_target).is_none());
}

#[test]
fn pinned_digest_mismatch_is_refused() {
    let bytes = catalog_bytes(vec![record_json(key_json(&fill('d'), "text_generation"))]);
    let other = digest_of(b"some other approved catalog");
    assert_eq!(
        EvidenceCatalog::from_pinned_bytes(&bytes, &other).err(),
        Some(CatalogError::DigestMismatch)
    );
}

#[test]
fn malformed_pin_is_refused_before_hashing() {
    let bytes = catalog_bytes(vec![record_json(key_json(&fill('d'), "text_generation"))]);
    let upper = digest_of(&bytes).to_ascii_uppercase();
    let non_hex = fill('g');
    for pin in [upper.as_str(), "", "abc", non_hex.as_str()] {
        assert_eq!(
            EvidenceCatalog::from_pinned_bytes(&bytes, pin).err(),
            Some(CatalogError::InvalidPin),
            "pin {pin:?}"
        );
    }
}

#[test]
fn catalog_over_size_cap_is_refused_even_when_pinned() {
    let bytes = vec![b' '; MAX_CATALOG_BYTES + 1];
    assert_eq!(parse(&bytes).err(), Some(CatalogError::TooLarge));
}

#[test]
fn unsupported_schema_version_is_refused() {
    let record = record_json(key_json(&fill('d'), "text_generation"));
    for version in [0, 2, u16::MAX] {
        let value = json!({ "schema_version": version, "records": [record.clone()] });
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(parse(&bytes).err(), Some(CatalogError::UnsupportedSchema));
    }
}

#[test]
fn unknown_fields_are_refused_at_every_level() {
    let good = record_json(key_json(&fill('d'), "text_generation"));
    let mut top = json!({ "schema_version": 1, "records": [good.clone()] });
    top["approved"] = json!(true);
    let mut in_record = good.clone();
    in_record["note"] = json!("x");
    let mut in_key = good;
    in_key["key"]["model_id"] = json!("m");
    let records = |r: Value| json!({ "schema_version": 1, "records": [r] });
    for value in [top, records(in_record), records(in_key)] {
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(parse(&bytes).err(), Some(CatalogError::InvalidJson));
    }
}

#[test]
fn duplicate_applicability_keys_are_refused() {
    let first = record_json(key_json(&fill('d'), "text_generation"));
    let mut second = first.clone();
    second["receipt_sha256"] = json!(fill('f'));
    second["quality_bps"] = json!(10_000);
    let bytes = catalog_bytes(vec![first, second]);
    assert_eq!(parse(&bytes).err(), Some(CatalogError::DuplicateKey));
}

#[test]
fn empty_and_invalid_records_are_refused() {
    assert_eq!(
        parse(&catalog_bytes(vec![])).err(),
        Some(CatalogError::InvalidCount)
    );
    let mutations: [(&str, Value); 4] = [
        ("quality_bps", json!(10_001)),
        ("p95_inference_ms", json!(0)),
        ("p95_cold_load_ms", json!(0)),
        ("receipt_sha256", json!("not-a-digest")),
    ];
    for (field, bad) in mutations {
        let mut record = record_json(key_json(&fill('d'), "text_generation"));
        record[field] = bad;
        let bytes = catalog_bytes(vec![record]);
        assert_eq!(
            parse(&bytes).err(),
            Some(CatalogError::InvalidRecord),
            "{field}"
        );
    }
}

#[test]
fn lookup_for_workload_matches_pinned_workload() {
    let pinned = workload("text_generation", '1');
    let bytes = catalog_bytes(vec![record_json(key_json(
        pinned.sha256(),
        "text_generation",
    ))]);
    let catalog = parse(&bytes).unwrap();
    let wanted = key(pinned.sha256(), InferenceTask::TextGeneration);
    let record = catalog
        .lookup_for_workload(&wanted, &pinned)
        .expect("match");
    assert_eq!(record.key, wanted);
}

#[test]
fn lookup_for_workload_refuses_other_workload_digest() {
    let approved = workload("text_generation", '1');
    let other = workload("text_generation", '6');
    assert_ne!(approved.sha256(), other.sha256());
    let bytes = catalog_bytes(vec![record_json(key_json(
        approved.sha256(),
        "text_generation",
    ))]);
    let catalog = parse(&bytes).unwrap();
    let wanted = key(approved.sha256(), InferenceTask::TextGeneration);
    assert!(catalog.lookup(&wanted).is_some());
    assert!(catalog.lookup_for_workload(&wanted, &other).is_none());
}

#[test]
fn lookup_for_workload_refuses_task_mismatch() {
    // The record exists under the embedding workload's digest but claims a
    // text-generation task, so the descriptor's own task must veto it.
    let embedding = workload("embedding", '1');
    assert_eq!(embedding.task(), InferenceTask::Embedding);
    let bytes = catalog_bytes(vec![record_json(key_json(
        embedding.sha256(),
        "text_generation",
    ))]);
    let catalog = parse(&bytes).unwrap();
    let wanted = key(embedding.sha256(), InferenceTask::TextGeneration);
    assert!(catalog.lookup(&wanted).is_some());
    assert!(catalog.lookup_for_workload(&wanted, &embedding).is_none());
}
