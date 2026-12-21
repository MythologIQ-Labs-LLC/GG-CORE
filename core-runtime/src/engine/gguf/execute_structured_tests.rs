//! Native grammar evidence for #315 on the pinned Qwen2.5-0.5B fixture.
//! Skips without the real model unless GG_CORE_REQUIRE_REAL_MODEL=1.

use super::super::backend::LlamaBackendInner;
use super::super::GgufConfig;
use super::*;

const ENUM_AND_INTEGER: &[u8] = br#"{"type":"object","properties":{"answer":{"type":"integer"},"kind":{"type":"string","enum":["ok","retry"]}},"required":["answer","kind"],"additionalProperties":false}"#;

/// One schema per supported construct, plus the generated tool-intent union.
fn grammars() -> Vec<String> {
    let schemas: [&[u8]; 4] = [
        ENUM_AND_INTEGER,
        br#"{"type":"object","properties":{},"required":[],"additionalProperties":false}"#,
        br#"{"type":"object","properties":{"items":{"type":"array","items":{"type":"array","items":{"type":"boolean"}}},"none":{"type":"null"},"text":{"type":"string"}},"required":["items","none","text"],"additionalProperties":false}"#,
        br#"{"type":"object","properties":{"inner":{"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}},"required":["inner"],"additionalProperties":false}"#,
    ];
    let mut grammars: Vec<String> = schemas
        .iter()
        .map(|schema| {
            StructuredContract::compile(schema)
                .unwrap()
                .gbnf()
                .to_owned()
        })
        .collect();
    let toolset = br#"{"schema_version":1,"tools":[{"name":"lookup","arguments":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}}]}"#;
    let tools = crate::engine::structured::ToolIntentContract::compile(toolset).unwrap();
    let wire = StructuredContract::compile(tools.schema_json().as_bytes()).unwrap();
    grammars.push(wire.gbnf().to_owned());
    grammars
}

fn load() -> Option<LlamaBackendInner> {
    let path = super::super::test_fixture::real_model()?;
    let gguf = GgufConfig {
        n_ctx: 1024,
        n_threads: 2,
        n_gpu_layers: 0,
        n_contexts: 1,
        ..Default::default()
    };
    Some(LlamaBackendInner::load(path, &gguf).expect("real Qwen fixture must load"))
}

/// The bundled llama.cpp parser accepts every generated GBNF (bounded
/// whitespace, bounded array repetition, no `-0`): the native constructor
/// returns a non-null sampler instead of a grammar parse error.
#[test]
fn llama_cpp_parses_every_generated_grammar() {
    let Some(backend) = load() else {
        return;
    };
    for gbnf in grammars() {
        assert!(
            LlamaSampler::grammar(&backend.model, &gbnf, "root").is_ok(),
            "llama.cpp refused generated grammar:\n{gbnf}"
        );
    }
}

/// End to end on one prepared context: the grammar forces a complete
/// document, EOG is the only legal token after the root closes (no trailing
/// whitespace), and the emitted bytes validate against the same contract.
#[test]
fn constrained_generation_completes_and_validates_on_the_fixture() {
    let _serial = super::super::test_fixture::serial();
    let Some(backend) = load() else {
        return;
    };
    let contract = StructuredContract::compile(ENUM_AND_INTEGER).unwrap();
    let config = InferenceConfig {
        max_tokens: Some(64),
        temperature: 0.0,
        ..InferenceConfig::default()
    };
    let mut ctx = backend.create_context().expect("fixture context");
    let prompt = "Reply with JSON: answer is 42 and kind is ok.\n";
    let result = backend
        .generate_structured_in(&mut ctx, prompt, &config, &contract, None)
        .expect("grammar-constrained generation must complete");
    assert_eq!(result.finish_reason, FinishReason::Stop);
    assert!((1..=64).contains(&result.tokens_generated));
    assert!(contract.validate_output(result.text.as_bytes()).is_ok());
    assert!(!result.text.contains("<|"), "no control-token text in data");
    assert_eq!(
        result.text.trim_end(),
        result.text,
        "no trailing whitespace"
    );
}

#[test]
fn structured_config_requires_a_bounded_token_budget() {
    for max_tokens in [None, Some(0), Some(MAX_STRUCTURED_TOKENS + 1)] {
        let config = InferenceConfig {
            max_tokens,
            ..InferenceConfig::default()
        };
        assert!(validate_config(&config).is_err(), "{max_tokens:?}");
    }
    let config = InferenceConfig {
        max_tokens: Some(MAX_STRUCTURED_TOKENS),
        ..InferenceConfig::default()
    };
    assert!(validate_config(&config).is_ok());
}

#[test]
fn out_of_range_token_ids_are_blocked() {
    let blocked = vec![false, true];
    assert!(!is_blocked(&blocked, LlamaToken::new(0)));
    assert!(is_blocked(&blocked, LlamaToken::new(1)));
    assert!(is_blocked(&blocked, LlamaToken::new(2)));
    assert!(is_blocked(&blocked, LlamaToken::new(-1)));
}

#[test]
fn only_a_strictly_smaller_requested_budget_is_attributable() {
    for (requested, room, expected) in [(1, 2, true), (1, 1, false), (2, 1, false), (0, 1, false)] {
        let refusal = budget_refusal(requested, room);
        assert_eq!(
            matches!(refusal, InferenceError::OutputFiltered { reason }
                if reason == crate::engine::structured::TOKEN_LIMIT),
            expected
        );
    }
}

#[test]
fn one_non_eog_token_refuses_without_returning_a_prefix() {
    let _serial = super::super::test_fixture::serial();
    let Some(backend) = load() else {
        return;
    };
    let contract = StructuredContract::compile(ENUM_AND_INTEGER).unwrap();
    let config = InferenceConfig {
        max_tokens: Some(1),
        temperature: 0.0,
        ..InferenceConfig::default()
    };
    let mut ctx = backend.create_context().expect("fixture context");
    let prompt = "Reply with JSON.";
    let result = backend.generate_structured_in(&mut ctx, prompt, &config, &contract, None);
    assert!(
        matches!(result, Err(InferenceError::OutputFiltered { reason })
        if reason == crate::engine::structured::TOKEN_LIMIT)
    );
}
