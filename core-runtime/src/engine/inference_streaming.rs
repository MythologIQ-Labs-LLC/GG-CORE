//! GGUF streaming inference for `InferenceEngine`.
//!
//! Extracted from `inference.rs` (Section 4 Razor) as a child module so it
//! retains access to the engine's private registry. Behaviorally identical to
//! the pre-extraction methods; only the streaming path (which downcasts to the
//! concrete `GgufGenerator`) lives here.
//!
//! A request may carry a prefix-reuse scope. Only a GGUF model loaded with
//! `GG_CORE_PREFIX_CACHE=on` acts on it; otherwise the stream runs exactly
//! the unscoped `generate_stream` path. A clean completion terminal carries
//! the usage the generator measured (prompt and completion tokens, finish
//! reason).

use super::{InferenceConfig, InferenceEngine, InferenceError};
use crate::engine::gguf::GgufGenerator;
use crate::engine::{ReuseScope, StreamTerminal, StreamUsage, TokenStreamSender};

type StopCheck<'a> = Option<&'a (dyn Fn() -> bool + Send + Sync)>;

impl InferenceEngine {
    /// Run streaming inference, sending tokens to the provided sender.
    ///
    /// Looks up the model, downcasts to `GgufGenerator`, and calls
    /// `generate_stream()`. Designed for use with `spawn_blocking`.
    pub(crate) fn run_stream_sync(
        &self,
        model_id: &str,
        prompt: &str,
        config: &InferenceConfig,
        sender: TokenStreamSender,
        security: Option<&crate::security::SecurityPipeline>,
        should_stop: StopCheck<'_>,
    ) -> Result<(), InferenceError> {
        self.run_stream_scoped(
            model_id,
            prompt,
            config,
            sender,
            security,
            should_stop,
            None,
        )
    }

    /// [`Self::run_stream_sync`] for a request that may reuse KV kept by an
    /// earlier request with the same `scope` (`None`: the unscoped path).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_stream_scoped(
        &self,
        model_id: &str,
        prompt: &str,
        config: &InferenceConfig,
        sender: TokenStreamSender,
        security: Option<&crate::security::SecurityPipeline>,
        should_stop: StopCheck<'_>,
        scope: Option<ReuseScope>,
    ) -> Result<(), InferenceError> {
        let run = StreamRun {
            security,
            should_stop,
            scope,
        };
        // Emit exactly one terminal frame for every outcome — including the
        // lookup/downcast failures below — so a client can always distinguish a
        // completed stream from an errored one (B-24a).
        let trace =
            crate::telemetry::native_request_trace::Scope::enter(sender.performance_trace_id());
        let result = self.stream_tokens(model_id, prompt, config, &sender, run);
        // A cooperative cancellation/timeout must never be reported as a
        // successful complete generation, even if the backend returned Ok.
        let result = result.and_then(|usage| {
            stop_or_send_failure(&sender, should_stop)?;
            Ok(usage)
        });
        if let Some(trace) = trace {
            trace.finish(result.as_ref().ok());
        }
        let terminal = match &result {
            Ok(usage) => StreamTerminal::Complete(usage.clone()),
            Err(e) => StreamTerminal::Error(e.to_string()),
        };
        let _ = sender.end_blocking(terminal);
        result.map(|_usage| ())
    }

    /// Stream frames for a prompt (no terminal — the caller owns that). When
    /// `security` is present the output is detokenized + egress-sanitized
    /// in-runtime and emitted as sanitized text frames (B-24b); otherwise raw
    /// token frames.
    fn stream_tokens(
        &self,
        model_id: &str,
        prompt: &str,
        config: &InferenceConfig,
        sender: &TokenStreamSender,
        run: StreamRun<'_>,
    ) -> Result<StreamUsage, InferenceError> {
        // Take the lease (Arc clone) and drop the read lock before calling
        // into the model. A native streaming worker may outlive its Tokio
        // runtime, so no reactor is required; while the model is fenced for a
        // drain-before-unload switch the wait is bounded by `should_stop`.
        let model = self.admit_blocking(model_id, run.should_stop)?;

        let generator = model
            .as_any()
            .downcast_ref::<GgufGenerator>()
            .ok_or_else(|| {
                InferenceError::ExecutionFailed("model does not support streaming".into())
            })?;

        run.generate(generator, prompt, config, sender)
            .map_err(|e| InferenceError::ExecutionFailed(e.to_string()))
    }
}

/// Per-stream inputs beyond the prompt: egress security, the stop check
/// and the optional reuse scope.
struct StreamRun<'a> {
    security: Option<&'a crate::security::SecurityPipeline>,
    should_stop: StopCheck<'a>,
    scope: Option<ReuseScope>,
}

impl StreamRun<'_> {
    /// Run the generator. `None`, or prefix reuse off for this model, is
    /// exactly today's `generate_stream` path.
    fn generate(
        self,
        generator: &GgufGenerator,
        prompt: &str,
        config: &InferenceConfig,
        sender: &TokenStreamSender,
    ) -> Result<StreamUsage, crate::engine::InferenceError> {
        use crate::security::stream_sanitizer::StreamSanitizer;

        let mut sanitizer = self.security.map(StreamSanitizer::new);
        let sanitizer = sanitizer.as_mut();
        let stop = self.should_stop;
        match self.scope.filter(|_| generator.prefix_cache_enabled()) {
            None => generator.generate_stream(prompt, config, sender, stop, sanitizer),
            Some(scope) => generator.generate_stream_scoped(
                prompt,
                config,
                sender,
                stop,
                sanitizer,
                Some(scope),
            ),
        }
    }
}

/// A cooperative cancellation/timeout, or a frame the consumer never
/// received (stalled reader, deadline, gone), must never be reported as a
/// successful complete generation, even if the backend returned `Ok`.
fn stop_or_send_failure(
    sender: &TokenStreamSender,
    should_stop: StopCheck<'_>,
) -> Result<(), InferenceError> {
    if should_stop.is_some_and(|check| check()) {
        return Err(InferenceError::ExecutionFailed(
            "stream cancelled or deadline exceeded".into(),
        ));
    }
    match sender.failure() {
        None => Ok(()),
        Some(failure) => Err(InferenceError::ExecutionFailed(failure.to_string())),
    }
}

#[cfg(test)]
#[path = "inference_streaming_no_runtime_tests.rs"]
mod no_runtime_tests;
