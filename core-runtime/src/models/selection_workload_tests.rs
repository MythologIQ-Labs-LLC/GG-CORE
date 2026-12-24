//! Model-free tests for the fail-closed, digest-pinned workload descriptor.

use super::*;
use serde_json::{json, Value};

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn fill(c: char) -> String {
    c.to_string().repeat(64)
}

/// A valid unary text-generation descriptor; tests mutate one field at a time.
fn text_generation() -> Value {
    json!({
        "schema_version": 1,
        "task": "text_generation",
        "mode": "unary",
        "dataset_sha256": fill('1'),
        "rubric_sha256": fill('2'),
        "harness_sha256": fill('3'),
        "preprocessing_sha256": fill('4'),
        "execution_protocol_sha256": fill('5'),
        "max_input_bytes": 4096,
        "max_input_tokens": 1024,
        "concurrency": 2,
        "batch_size": 1,
        "context_tokens": 4096,
        "timeout_ms": 30000,
        "generation": { "max_tokens": 256, "temperature": 0.7, "top_p": 0.9, "top_k": 40 }
    })
}

fn typed(task: &str, mode: &str, batch_size: u32) -> Value {
    let mut value = text_generation();
    value["task"] = json!(task);
    value["mode"] = json!(mode);
    value["batch_size"] = json!(batch_size);
    value["generation"] = Value::Null;
    value
}

fn parse(value: &Value) -> Result<PinnedWorkload, WorkloadError> {
    let bytes = serde_json::to_vec(value).unwrap();
    PinnedWorkload::from_pinned_bytes(&bytes, &digest_of(&bytes))
}

fn assert_invalid(value: &Value, case: &str) {
    assert_eq!(
        parse(value).err(),
        Some(WorkloadError::InvalidDescriptor),
        "{case}"
    );
}

#[test]
fn valid_descriptor_exposes_pinned_digest_and_task() {
    let bytes = serde_json::to_vec(&text_generation()).unwrap();
    let pin = digest_of(&bytes);
    let workload = PinnedWorkload::from_pinned_bytes(&bytes, &pin).expect("valid");
    assert_eq!(workload.sha256(), pin);
    assert_eq!(workload.task(), InferenceTask::TextGeneration);
}

#[test]
fn valid_mode_task_matrix_cells_parse() {
    let mut streaming = text_generation();
    streaming["mode"] = json!("streaming");
    let cells = [
        (streaming, InferenceTask::TextGeneration),
        (
            typed("embedding", "typed_batch", 2),
            InferenceTask::Embedding,
        ),
        (
            typed("embedding", "typed_single", 1),
            InferenceTask::Embedding,
        ),
        (
            typed("classification", "typed_single", 1),
            InferenceTask::Classification,
        ),
    ];
    for (value, task) in cells {
        let workload = parse(&value).expect("valid matrix cell");
        assert_eq!(workload.task(), task);
    }
}

#[test]
fn pinned_digest_mismatch_is_refused() {
    let bytes = serde_json::to_vec(&text_generation()).unwrap();
    let mut other = text_generation();
    other["concurrency"] = json!(3);
    let other_pin = digest_of(&serde_json::to_vec(&other).unwrap());
    assert_eq!(
        PinnedWorkload::from_pinned_bytes(&bytes, &other_pin).err(),
        Some(WorkloadError::DigestMismatch)
    );
    let upper = digest_of(&bytes).to_ascii_uppercase();
    assert_eq!(
        PinnedWorkload::from_pinned_bytes(&bytes, &upper).err(),
        Some(WorkloadError::InvalidPin)
    );
}

#[test]
fn oversized_schema_and_unknown_fields_are_refused() {
    let big = vec![b' '; MAX_WORKLOAD_BYTES + 1];
    assert_eq!(
        PinnedWorkload::from_pinned_bytes(&big, &digest_of(&big)).err(),
        Some(WorkloadError::TooLarge)
    );
    let mut schema = text_generation();
    schema["schema_version"] = json!(2);
    assert_eq!(parse(&schema).err(), Some(WorkloadError::UnsupportedSchema));
    let mut extra = text_generation();
    extra["prompt"] = json!("raw prompts never enter this schema");
    assert_eq!(parse(&extra).err(), Some(WorkloadError::InvalidJson));
    let mut nested = text_generation();
    nested["generation"]["seed"] = json!(7);
    assert_eq!(parse(&nested).err(), Some(WorkloadError::InvalidJson));
    let mut mode = text_generation();
    mode["mode"] = json!("batch");
    assert_eq!(parse(&mode).err(), Some(WorkloadError::InvalidJson));
}

#[test]
fn text_generation_requires_unary_or_streaming_with_generation() {
    let mut no_generation = text_generation();
    no_generation["generation"] = Value::Null;
    assert_invalid(&no_generation, "unary without generation");
    let mut typed_single = text_generation();
    typed_single["mode"] = json!("typed_single");
    assert_invalid(&typed_single, "text generation typed_single");
    let mut typed_batch = text_generation();
    typed_batch["mode"] = json!("typed_batch");
    typed_batch["batch_size"] = json!(2);
    assert_invalid(&typed_batch, "text generation typed_batch");
    let mut batched = text_generation();
    batched["mode"] = json!("streaming");
    batched["batch_size"] = json!(2);
    assert_invalid(&batched, "streaming generation batch_size 2");
}

#[test]
fn typed_tasks_refuse_wrong_mode_batch_or_generation() {
    let cases = [
        (typed("embedding", "unary", 1), "embedding unary"),
        (typed("embedding", "streaming", 1), "embedding streaming"),
        (typed("embedding", "typed_batch", 1), "typed_batch of one"),
        (typed("embedding", "typed_single", 2), "typed_single of two"),
        (
            typed("classification", "typed_batch", 2),
            "classification batch",
        ),
        (typed("classification", "unary", 1), "classification unary"),
        (
            typed("classification", "streaming", 1),
            "classification stream",
        ),
    ];
    for (value, case) in cases {
        assert_invalid(&value, case);
    }
    let mut with_generation = typed("embedding", "typed_single", 1);
    with_generation["generation"] = text_generation()["generation"].clone();
    assert_invalid(&with_generation, "embedding with generation block");
    let mut batch_generation = typed("embedding", "typed_batch", 2);
    batch_generation["generation"] = text_generation()["generation"].clone();
    assert_invalid(&batch_generation, "embedding batch with generation");
}

#[test]
fn context_overflow_is_refused() {
    let mut over = text_generation();
    over["generation"]["max_tokens"] = json!(3073);
    assert_invalid(&over, "input + generation exceeds context");
    let mut exact = text_generation();
    exact["generation"]["max_tokens"] = json!(3072);
    assert!(parse(&exact).is_ok(), "input + generation == context fits");
    let mut wrap = text_generation();
    wrap["max_input_tokens"] = json!(u32::MAX);
    wrap["context_tokens"] = json!(u32::MAX);
    wrap["generation"]["max_tokens"] = json!(1);
    assert_invalid(&wrap, "u32 overflow of input + generation");
    let mut short = typed("embedding", "typed_single", 1);
    short["context_tokens"] = json!(512);
    assert_invalid(&short, "context smaller than max input tokens");
}

#[test]
fn max_input_bytes_above_engine_limit_is_refused() {
    let limit = u32::try_from(MAX_TEXT_BYTES).unwrap();
    let mut at_limit = text_generation();
    at_limit["max_input_bytes"] = json!(limit);
    assert!(parse(&at_limit).is_ok(), "MAX_TEXT_BYTES itself is allowed");
    let mut over = text_generation();
    over["max_input_bytes"] = json!(limit + 1);
    assert_invalid(&over, "max_input_bytes over MAX_TEXT_BYTES");
    let mut zero = text_generation();
    zero["max_input_bytes"] = json!(0);
    assert_invalid(&zero, "zero max_input_bytes");
}

#[test]
fn limits_digests_and_generation_params_are_enforced() {
    let batch_limit = u32::try_from(MAX_BATCH_SIZE).unwrap();
    let mutations: [(&str, Value); 6] = [
        ("concurrency", json!(0)),
        ("max_input_tokens", json!(0)),
        ("timeout_ms", json!(0)),
        ("timeout_ms", json!(InferenceParams::MAX_TIMEOUT_MS + 1)),
        ("rubric_sha256", json!("not-a-digest")),
        ("harness_sha256", json!(fill('A'))),
    ];
    for (field, bad) in mutations {
        let mut value = text_generation();
        value[field] = bad;
        assert_invalid(&value, field);
    }
    assert_invalid(
        &typed("embedding", "typed_batch", batch_limit + 1),
        "batch over MAX_BATCH_SIZE",
    );
    let mut temperature = text_generation();
    temperature["generation"]["temperature"] = json!(2.5);
    assert_invalid(&temperature, "temperature out of range");
    let mut top_p = text_generation();
    top_p["generation"]["top_p"] = json!(0.0);
    assert_invalid(&top_p, "top_p zero");
}
