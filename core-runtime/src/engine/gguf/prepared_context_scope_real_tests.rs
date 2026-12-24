//! Real-model, end-to-end scope wiring: scopes derived from authenticated
//! IPC sessions (`ipc::reuse_scope`) reach the generator through
//! `InferenceEngine::run_scoped` / `run_stream_scoped`. Two requests in the
//! same session reuse the shared prefix (the reused length is printed);
//! another session never does. Skips on an LFS pointer unless
//! GG_CORE_REQUIRE_REAL_MODEL=1.
//!
//! Plain `#[test]`s: the native stream path blocks on the engine's model
//! store, which must not run inside a Tokio runtime, and the reuse probe is
//! thread-local, so every request runs on the test thread.

use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;

use super::super::test_fixture;
use super::super::GgufConfig;
use super::test_probe::take_reused;
use super::*;
use crate::engine::{InferenceEngine, InferenceParams, StopControl, StreamTerminal, TokenStream};
use crate::ipc::reuse_scope::session_scope;
use crate::ipc::SessionAuth;

const MODEL: &str = "qwen-scope";

fn engine() -> Option<InferenceEngine> {
    let path = test_fixture::real_model()?;
    let cfg = GgufConfig {
        n_ctx: 4096,
        n_threads: 4,
        n_gpu_layers: 0,
        n_contexts: 1,
        prefix_cache: true,
        ..Default::default()
    };
    let generator = GgufGenerator::load(MODEL.into(), path, &cfg).expect("load real fixture");
    assert!(
        generator.prefix_cache_enabled(),
        "prefix_cache must reach the shape"
    );
    let engine = InferenceEngine::new(8192);
    let handle = crate::models::ModelHandle::new(1);
    block_on(engine.register_model(MODEL.into(), handle, Arc::new(generator)));
    Some(engine)
}

/// Two authenticated sessions (two handshakes) and their scopes.
fn two_session_scopes() -> (ReuseScope, ReuseScope) {
    let secret = "scope-real-test-token";
    let auth = SessionAuth::new(secret, Duration::from_secs(300));
    let a = block_on(auth.authenticate(secret)).expect("session a");
    let b = block_on(auth.authenticate(secret)).expect("session b");
    (session_scope(&a), session_scope(&b))
}

fn params() -> InferenceParams {
    InferenceParams {
        max_tokens: 24,
        temperature: 0.0,
        top_p: 1.0,
        top_k: 1,
        ..InferenceParams::default()
    }
}

/// A long shared system prompt (well over two 256-token batches).
fn prompt(question: &str) -> String {
    let system = "You are a careful assistant. Answer briefly and accurately. ".repeat(60);
    format!("{system}\nQuestion: {question}\nAnswer:")
}

fn unary(engine: &InferenceEngine, p: &str, scope: Option<ReuseScope>) -> String {
    let control = StopControl::default();
    block_on(engine.run_scoped(MODEL, p, &params(), &control, None, scope))
        .expect("generate")
        .output
}

#[test]
fn same_session_reuses_and_another_session_does_not() {
    let _serial = test_fixture::serial();
    let Some(engine) = engine() else {
        return;
    };
    let (scope_a, scope_b) = two_session_scopes();
    let second = prompt("What colour is a clear daytime sky?");
    unary(&engine, &prompt("Name a large ocean."), Some(scope_a));
    assert_eq!(take_reused(), Some(0), "a session's first request is cold");
    let warm = unary(&engine, &second, Some(scope_a));
    let reused = take_reused().expect("scoped prefill ran");
    eprintln!("session A second request reused {reused} prompt tokens");
    assert!(reused >= 512, "shared system prompt reused, got {reused}");
    let other = unary(&engine, &second, Some(scope_b));
    let reused_b = take_reused().expect("scoped prefill ran");
    eprintln!("session B reused {reused_b} prompt tokens");
    assert_eq!(reused_b, 0, "session B must never reuse session A's KV");
    assert_eq!(warm, other, "warm output equals the cold output");
    let unscoped = unary(&engine, &second, None);
    assert_eq!(take_reused(), None, "no scope takes the plain path");
    assert_eq!(unscoped, other);
}

#[test]
fn streaming_reuses_within_a_session_and_reports_usage() {
    let _serial = test_fixture::serial();
    let Some(engine) = engine() else {
        return;
    };
    let (scope_a, scope_b) = two_session_scopes();
    let config = params().to_config();
    let stream = |p: &str, scope| {
        let (tx, rx) = TokenStream::new(128, crate::engine::StreamBound::default());
        engine
            .run_stream_scoped(MODEL, p, &config, tx, None, None, scope)
            .expect("stream");
        block_on(rx.collect())
    };
    stream(&prompt("Name a planet."), Some(scope_a));
    assert_eq!(take_reused(), Some(0));
    let (tokens, terminal) = stream(&prompt("Name a river."), Some(scope_a));
    let reused = take_reused().expect("scoped prefill ran");
    eprintln!("streaming session A reused {reused} prompt tokens");
    assert!(reused >= 512, "shared system prompt reused, got {reused}");
    let usage = match terminal {
        StreamTerminal::Complete(usage) => usage,
        other => panic!("clean stream must complete, got {other:?}"),
    };
    let eog = usize::from(usage.finish_reason == Some(FinishReason::Stop));
    assert_eq!(
        usage.completion_tokens,
        u32::try_from(tokens.len() - eog).ok()
    );
    assert!(usage.prompt_tokens.is_some_and(|n| n as usize > reused));
    stream(&prompt("Name a river."), Some(scope_b));
    assert_eq!(take_reused(), Some(0), "another session never reuses");
}
