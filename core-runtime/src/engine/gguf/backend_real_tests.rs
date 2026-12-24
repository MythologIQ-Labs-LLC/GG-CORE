//! Real-model batch/context-window regression (moved from backend.rs).

use super::super::GgufConfig;
use super::*;

#[test]
fn real_model_long_prompt_beyond_batch() {
    // Skips on an LFS pointer unless GG_CORE_REQUIRE_REAL_MODEL=1.
    let Some(path) = super::super::test_fixture::real_model() else {
        return;
    };

    let gguf = GgufConfig {
        n_ctx: 2048,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts: 1,
        ..Default::default()
    };
    let backend = LlamaBackendInner::load(path, &gguf).expect("real Qwen fixture must load");
    let prompt = "The brown fox walks beside a clear river under a quiet blue sky. ".repeat(100);
    let tokens = backend.tokenize(&prompt).expect("tokenize fixture prompt");
    let context = backend.create_context().expect("create fixture context");
    let batch_cap = context.n_batch().min(context.n_ubatch()) as usize;
    assert!(
        tokens.len() > 512,
        "fixture must exceed the old single-batch ceiling"
    );
    assert!(
        tokens.len() > batch_cap,
        "fixture must exercise multiple actual decode batches (cap: {batch_cap})"
    );
    assert!(
        tokens.len() < context.n_ctx() as usize,
        "fixture must remain inside the context window"
    );
    drop(context);
    let result = backend
        .generate(
            &prompt,
            &InferenceConfig {
                max_tokens: Some(4),
                ..InferenceConfig::default()
            },
        )
        .expect("long prompt must not terminate native inference");
    assert!(result.tokens_generated <= 4);

    // The other side of the batch/context distinction: a prompt that does
    // not fit in the configured context must return an ordinary Rust error.
    // Native llama.cpp must never receive an oversized decode request.
    let overlong = "The brown fox walks beside a clear river under a quiet blue sky. ".repeat(500);
    let overlong_tokens = backend
        .tokenize(&overlong)
        .expect("tokenize overflow fixture");
    assert!(
        overlong_tokens.len() >= 4096,
        "overflow fixture must exceed even the configured 4096-token context"
    );
    assert!(matches!(
        backend.generate(&overlong, &InferenceConfig::default()),
        Err(InferenceError::InputValidation(_))
    ));

    // Release the 2048-token model before loading the 4096-token one so the
    // test holds one fixture at a time (the llama backend is process-wide).
    drop(backend);

    // An actual Alden-style prompt also exceeds the old 2048-token
    // context, so bounded batching alone would not be enough. The
    // producer daemon must apply GG_CORE_N_CTX=4096 to model loading.
    let long_context = GgufConfig {
        n_ctx: 4096,
        ..gguf.clone()
    };
    let long_backend = LlamaBackendInner::load(path, &long_context)
        .expect("GGUF fixture with 4096-token context must load");
    let persona = "The brown fox walks beside a clear river under a quiet blue sky. ".repeat(220);
    let persona_tokens = long_backend
        .tokenize(&persona)
        .expect("tokenize Alden-class fixture");
    assert!(
        persona_tokens.len() > 2048,
        "Alden-class fixture must exceed the old default context"
    );
    assert!(
        persona_tokens.len() < long_context.n_ctx as usize,
        "fixture must fit in configured 4096-token context"
    );
    let persona_result = long_backend
        .generate(
            &persona,
            &InferenceConfig {
                max_tokens: Some(4),
                ..InferenceConfig::default()
            },
        )
        .expect("generation must work with the configured extended context");
    assert!(persona_result.tokens_generated <= 4);

    assert!(matches!(
        long_backend.generate(&overlong, &InferenceConfig::default()),
        Err(InferenceError::InputValidation(_))
    ));
    long_backend
        .generate("Answer in one word: hello.", &InferenceConfig::default())
        .expect("model remains usable after rejecting a long prompt");
}
