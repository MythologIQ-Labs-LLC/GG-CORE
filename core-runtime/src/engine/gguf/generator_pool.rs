//! Prepared-context wiring for `GgufGenerator` (plan v4 §5).
//!
//! Request order on both unary and streaming paths:
//! 1. `setup_stop` (resets the S3 decode record; still first),
//! 2. a non-creating, cancel-aware lease from this instance's pool,
//! 3. execution on the leased context (`execute.rs`),
//! 4. lease drop: verified reset and return, or discard and refill.
//!
//! A native decode/batch error taints the lease (KV integrity unknown).
//! A slot may hold KV kept for prefix reuse (`prepared_context_reuse.rs`);
//! unscoped requests clear it first (`PreparedContext::ensure_clean`).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use llama_cpp_2::context::LlamaContext;

use super::backend::LlamaBackendInner;
use super::context_pool::{Lease, PoolError, PoolStatus};
use super::context_refill::{prepare, PreparedPool};
use super::generator::GgufGenerator;
use super::prefill::StopCheck;
use super::prepared_context::PreparedContext;
use super::prepared_context_prefix::ReuseScope;
use super::stop_observe::{setup_stop, stopped, Phase};
use crate::engine::{FinishReason, GenerationResult, InferenceConfig, InferenceError, StreamUsage};
use crate::security::stream_sanitizer::StreamSanitizer;

pub(crate) type Pool = PreparedPool<PreparedContext>;

/// Upper bound on waiting for a lease; the request's own stop control
/// (cancel or deadline) ends the wait sooner.
pub(crate) const MAX_LEASE_WAIT: Duration = Duration::from_secs(30);

impl GgufGenerator {
    /// Create `capacity` contexts once (after their bytes were reserved).
    pub(super) fn prepare_pool(&self, capacity: usize) -> Result<(), InferenceError> {
        let inner = self.loaded()?;
        if self.pool.get().is_some() {
            return Err(InferenceError::ModelError(
                "contexts already prepared".into(),
            ));
        }
        super::offload::preflight_pool(
            &inner.shape,
            inner.working_memory_estimate(),
            capacity,
            inner.gpu_binding.as_ref(),
        )?;
        let owner = Arc::clone(inner);
        let pool = prepare(capacity, move |_slot| {
            PreparedContext::create(&owner).map_err(|e| e.to_string())
        })
        .map_err(InferenceError::ModelError)?;
        let slots = capacity.saturating_mul(inner.working_memory_estimate());
        self.pool
            .set(pool)
            .map_err(|_| InferenceError::ModelError("contexts already prepared".into()))?;
        let total = inner.model_size().saturating_add(slots);
        self.memory_bytes.store(total, Ordering::SeqCst);
        tracing::info!(target: "gg_core::context_pool", model = %self.model_id, capacity, slot_bytes = inner.working_memory_estimate(), "prepared contexts");
        Ok(())
    }

    /// Per-request bytes beyond the prepared pool (plan v4 §5).
    pub(super) fn pooled_working_estimate(&self) -> Option<usize> {
        let estimate = self.inner.as_ref()?.working_memory_estimate();
        let capacity = self.prepared_status().map_or(0, |s| s.capacity);
        Some(if estimate == usize::MAX || capacity == 0 {
            estimate
        } else {
            0
        })
    }

    /// Slot counts of the prepared pool, if prepared.
    pub fn prepared_status(&self) -> Option<PoolStatus> {
        self.pool.get().map(|p| p.pool().status())
    }

    fn loaded(&self) -> Result<&Arc<LlamaBackendInner>, InferenceError> {
        self.inner.as_ref().ok_or_else(|| {
            InferenceError::ModelError(format!("model '{}' not loaded", self.model_id))
        })
    }

    pub(super) fn run_unary(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        stop: StopCheck<'_>,
    ) -> Result<GenerationResult, InferenceError> {
        let run = self.with_lease(stop, |inner, ctx| {
            inner.generate_in(ctx, prompt, config, stop)
        })?;
        Ok(run.unwrap_or(GenerationResult {
            text: String::new(),
            tokens_generated: 0,
            finish_reason: FinishReason::Cancelled,
            prompt_tokens: None,
        }))
    }

    /// Backend-only unary constrained generation. Like the raw Model API,
    /// this does not establish authenticated request admission or egress
    /// safety. The secured caller must retain its model lease, deadline and
    /// resource guards and validate the post-egress document before delivery.
    /// No partial document is returned as a successful result.
    pub(crate) fn generate_structured_unfiltered(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        contract: &crate::engine::structured::StructuredContract,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<GenerationResult, InferenceError> {
        crate::engine::InferenceInput::Text(prompt.to_owned()).validate()?;
        super::execute_structured::validate_config(config)?;
        self.with_lease(stop, |inner, ctx| {
            inner.generate_structured_in(ctx, prompt, config, contract, stop)
        })?
        .ok_or_else(super::execute_structured::incomplete)
    }

    pub(super) fn run_stream(
        &self,
        prompt: &str,
        config: &InferenceConfig,
        sender: &crate::engine::TokenStreamSender,
        stop: StopCheck<'_>,
        sanitizer: Option<&mut StreamSanitizer>,
    ) -> Result<StreamUsage, InferenceError> {
        // `None` (stopped before execution) ends the stream with no frames;
        // the caller reports the stop.
        let usage = self.with_lease(stop, |inner, ctx| {
            inner.stream_in(ctx, prompt, config, sender, stop, sanitizer)
        })?;
        Ok(usage.unwrap_or_default())
    }

    /// Lease, run `f` on the leased (clean) context, then return or
    /// discard it. `Ok(None)`: stopped before any execution (S3 `setup`).
    fn with_lease<R>(
        &self,
        stop: StopCheck<'_>,
        f: impl FnOnce(&LlamaBackendInner, &mut LlamaContext<'_>) -> Result<R, InferenceError>,
    ) -> Result<Option<R>, InferenceError> {
        let Some(mut lease) = self.lease_bound(stop, MAX_LEASE_WAIT, None)? else {
            return Ok(None);
        };
        if let Err(reason) = lease.get_mut().ensure_clean() {
            lease.taint();
            return Err(InferenceError::ModelError(format!(
                "prepared context could not be cleared: {reason}"
            )));
        }
        let result = lease.get_mut().with(f);
        if result.as_ref().is_err_and(is_native_error) {
            lease.taint();
        }
        drop(lease);
        result.map(Some)
    }

    /// Lease a context bound to this instance (cancel-aware, up to
    /// `max_wait`), preferring a slot whose kept KV belongs to `scope`. The
    /// lease may hold kept KV: callers either reuse it under the same scope
    /// or call `ensure_clean`. `Ok(None)`: stopped first (S3 phase `setup`).
    pub(super) fn lease_bound(
        &self,
        stop: StopCheck<'_>,
        max_wait: Duration,
        scope: Option<&ReuseScope>,
    ) -> Result<Option<Lease<'_, PreparedContext>>, InferenceError> {
        self.loaded()?;
        if setup_stop(stop) {
            return Ok(None);
        }
        let never = || false;
        let check: &dyn Fn() -> bool = match stop {
            Some(s) => s,
            None => &never,
        };
        match self.acquire(check, max_wait, scope) {
            Err(LeaseMiss::Pool(PoolError::Stopped)) => {
                // S3 for a stop seen while waiting: phase setup, no decode.
                let _ = stopped(stop, Phase::Setup, 0, 0);
                Ok(None)
            }
            Err(miss) => Err(miss.into_error()),
            Ok(lease) => {
                #[cfg(test)]
                test_hooks::after_lease();
                Ok(Some(lease))
            }
        }
    }
}

fn no_context(error: PoolError, status: PoolStatus) -> InferenceError {
    InferenceError::ModelError(format!(
        "no prepared GGUF context available ({error:?}; capacity {}, live {}, leased {}, refilling {}); retry later",
        status.capacity, status.live, status.leased, status.refilling
    ))
}

/// Native failures whose KV effect is unknown (`decode:` / `batch:`).
pub(super) fn is_native_error(e: &InferenceError) -> bool {
    matches!(e, InferenceError::ModelError(m) if m.starts_with("decode:") || m.starts_with("batch:"))
}

/// Deterministic hook between lease and the first checkpoint (plan test 2).
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::RefCell;

    thread_local! {
        static AFTER_LEASE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Run `f` on this thread right after its next lease is granted.
    pub(crate) fn on_next_lease(f: impl FnOnce() + 'static) {
        AFTER_LEASE.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }

    pub(super) fn after_lease() {
        if let Some(f) = AFTER_LEASE.with(|h| h.borrow_mut().take()) {
            f();
        }
    }
}

#[path = "generator_pool_lease.rs"]
mod lease;
use lease::LeaseMiss;

#[cfg(test)]
#[path = "generator_pool_real_tests.rs"]
mod real_tests;
