//! Scoped per-slot prefix KV reuse (`GG_CORE_PREFIX_CACHE=on`).
//!
//! A request carrying a [`ReuseScope`] leases a slot (preferring one that
//! kept KV for the same scope), reuses the longest provably equivalent
//! prefix (`prepared_context_prefix`), prefills only the rest on the cold
//! N7 plan, and on success records what the KV now holds so the slot keeps
//! it through reset. Anything else fully resets: no scope, policy off, a
//! different scope or instance, a trim that llama.cpp refuses, or positions
//! that do not match afterwards.
//!
//! Isolation: the scope is an opaque key the caller derives from the
//! authenticated session; this layer never sees identities. The daemon
//! derives one scope per authenticated IPC session (`ipc::reuse_scope`)
//! and carries it through the queue to `InferenceEngine::run_scoped` /
//! `run_stream_scoped`, which call [`GgufGenerator::infer_scoped`] and
//! [`GgufGenerator::generate_stream_scoped`].

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::model::LlamaModel;

use super::backend::LlamaBackendInner;
use super::generator::GgufGenerator;
use super::generator_pool::{is_native_error, MAX_LEASE_WAIT};
use super::prefill::StopCheck;
use super::prepared_context_prefix::RetainedKv;
pub use super::prepared_context_prefix::ReuseScope;
use crate::engine::{
    FinishReason, GenerationResult, InferenceConfig, InferenceError, InferenceInput,
    InferenceOutput, StreamUsage,
};
use crate::security::stream_sanitizer::StreamSanitizer;

#[path = "prepared_context_reuse_exec.rs"]
mod exec;

/// The leased slot's reuse state for one scoped request.
pub(super) struct ReuseSlot<'a> {
    pub(super) scope: ReuseScope,
    pub(super) instance: usize,
    pub(super) kept: &'a mut Option<RetainedKv>,
}

impl GgufGenerator {
    /// Unary generation that may reuse KV kept by an earlier request with
    /// the same `scope` on this model instance. `None`, or the policy off,
    /// is exactly the unscoped path. Output equals a cold run.
    pub fn generate_scoped(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
        scope: Option<ReuseScope>,
    ) -> Result<GenerationResult, InferenceError> {
        validate(prompt, config)?;
        let Some(scope) = scope.filter(|_| self.prefix_cache_enabled()) else {
            return self.run_unary(prompt, config, stop);
        };
        let run = self.with_scoped_lease(stop, scope, |inner, ctx, slot| {
            inner.generate_reusing(ctx, prompt, config, stop, slot)
        })?;
        Ok(run.unwrap_or(GenerationResult {
            text: String::new(),
            tokens_generated: 0,
            finish_reason: FinishReason::Cancelled,
            prompt_tokens: None,
        }))
    }

    /// `Model::infer_cancellable` for a request carrying `scope`: the same
    /// input and config validation, then [`Self::generate_scoped`].
    pub fn infer_scoped(
        &self,
        input: &InferenceInput,
        config: &InferenceConfig,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
        scope: ReuseScope,
    ) -> Result<InferenceOutput, InferenceError> {
        input.validate()?;
        let prompt = self.prompt_of(input)?;
        self.generate_scoped(&prompt, config, stop, Some(scope))
            .map(InferenceOutput::Generation)
    }

    /// Streaming counterpart of [`Self::generate_scoped`].
    pub fn generate_stream_scoped(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
        sanitizer: Option<&mut StreamSanitizer>,
        scope: Option<ReuseScope>,
    ) -> Result<StreamUsage, InferenceError> {
        validate(prompt, config)?;
        let Some(scope) = scope.filter(|_| self.prefix_cache_enabled()) else {
            return self.run_stream(prompt, config, sender, stop, sanitizer);
        };
        let usage = self.with_scoped_lease(stop, scope, |inner, ctx, slot| {
            inner.stream_reusing(ctx, prompt, config, sender, stop, sanitizer, slot)
        })?;
        Ok(usage.unwrap_or_default())
    }

    /// Whether this instance was loaded with `prefix_cache` on and its
    /// memory supports partial reuse: recurrent, hybrid and sliding-window
    /// models always take the plain path (their cache state is not a plain
    /// per-position KV the equivalence argument covers).
    pub fn prefix_cache_enabled(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|i| i.shape.prefix_cache && reuse_supported(&i.model))
    }

    fn with_scoped_lease<R>(
        &self,
        stop: StopCheck<'_>,
        scope: ReuseScope,
        f: impl FnOnce(
            &LlamaBackendInner,
            &mut LlamaContext<'_>,
            ReuseSlot<'_>,
        ) -> Result<R, InferenceError>,
    ) -> Result<Option<R>, InferenceError> {
        let Some(mut lease) = self.lease_bound(stop, MAX_LEASE_WAIT, Some(&scope))? else {
            return Ok(None);
        };
        let instance = lease.get_mut().instance();
        let result = lease.get_mut().with_kv(|inner, ctx, kept| {
            let slot = ReuseSlot {
                scope,
                instance,
                kept,
            };
            f(inner, ctx, slot)
        });
        if result.as_ref().is_err_and(is_native_error) {
            lease.taint();
        }
        drop(lease);
        result.map(Some)
    }
}

fn reuse_supported(model: &LlamaModel) -> bool {
    let window = model
        .meta_val_str("general.architecture")
        .ok()
        .and_then(|arch| {
            model
                .meta_val_str(&format!("{arch}.attention.sliding_window"))
                .ok()
        })
        .is_some_and(|w| w.trim() != "0");
    !(model.is_recurrent() || model.is_hybrid() || window)
}

fn validate(prompt: &str, config: &InferenceConfig) -> Result<(), InferenceError> {
    if prompt.is_empty() {
        return Err(InferenceError::InputValidation(
            "prompt cannot be empty".into(),
        ));
    }
    config.validate()
}

/// Reused prefix length of the last scoped prefill on this thread.
#[cfg(test)]
pub(crate) mod test_probe {
    use std::cell::Cell;

    thread_local! {
        static REUSED: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn set_reused(n: usize) {
        REUSED.with(|c| c.set(Some(n)));
    }

    /// Take the last recorded value (`None`: no scoped prefill ran).
    pub(crate) fn take_reused() -> Option<usize> {
        REUSED.with(Cell::take)
    }
}

#[cfg(test)]
#[path = "prepared_context_reuse_real_tests.rs"]
mod real_tests;

#[cfg(test)]
#[path = "prepared_context_scope_real_tests.rs"]
mod scope_real_tests;
