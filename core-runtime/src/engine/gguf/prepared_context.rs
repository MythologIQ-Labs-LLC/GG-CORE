//! A llama context prepared once and reused across requests (plan v4 §2).
//!
//! `self_cell` owns the model instance (`Arc<LlamaBackendInner>`) and, tied
//! to it, the `LlamaContext` that borrows it; the dependent drops first.
//! Request-specific state is never stored here: the sampler chain is built
//! per request and the stop closure is a call argument. [`Reusable::reset`]
//! clears KV metadata and data, resets perf counters and *verifies* the
//! context is empty; any doubt is reported so the pool discards it.
//!
//! Prefix reuse (`GG_CORE_PREFIX_CACHE=on`, scoped requests only) is the one
//! exception: a slot whose last request recorded a [`RetainedKv`] keeps that
//! KV through reset, after verifying sequence 0 holds exactly the recorded
//! positions. A live slot therefore holds either empty KV or KV matching its
//! record; unscoped users call [`PreparedContext::ensure_clean`] first.

use std::sync::Arc;

use llama_cpp_2::context::LlamaContext;

use super::backend::LlamaBackendInner;
use super::context_pool::Reusable;
use super::prepared_context_prefix::{RetainedKv, ReuseScope};
use crate::engine::InferenceError;

self_cell::self_cell!(
    struct ContextCell {
        owner: Arc<LlamaBackendInner>,
        #[covariant]
        dependent: LlamaContext,
    }
);

/// What a context was created for; checked at lease and at every reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// Address of the owning model instance (`Arc::as_ptr`).
    pub instance: usize,
    pub n_ctx: u32,
    pub n_threads: i32,
    pub n_seq_max: u32,
}

pub(crate) struct PreparedContext {
    cell: ContextCell,
    binding: Binding,
    /// What sequence 0 holds when it was kept for prefix reuse.
    retained: Option<RetainedKv>,
}

impl PreparedContext {
    /// Create one context for `inner` (load or refiller thread only).
    pub(crate) fn create(inner: &Arc<LlamaBackendInner>) -> Result<Self, InferenceError> {
        let binding = inner.binding();
        let cell = ContextCell::try_new(Arc::clone(inner), |owner| owner.create_context())?;
        let made = Self {
            cell,
            binding,
            retained: None,
        };
        if made.observed_n_ctx() != binding.n_ctx {
            return Err(InferenceError::ModelError(
                "prepared context does not match its configured shape".into(),
            ));
        }
        Ok(made)
    }

    #[cfg(test)]
    pub fn binding(&self) -> Binding {
        self.binding
    }

    /// True when this context belongs to exactly `inner` (same instance).
    pub(crate) fn bound_to(&self, inner: &Arc<LlamaBackendInner>) -> bool {
        Arc::ptr_eq(self.cell.borrow_owner(), inner)
            && self.binding.instance == Arc::as_ptr(inner) as usize
    }

    /// Run `f` with the owning backend and its context.
    pub(crate) fn with<R>(
        &mut self,
        f: impl FnOnce(&LlamaBackendInner, &mut LlamaContext<'_>) -> R,
    ) -> R {
        self.cell.with_dependent_mut(|owner, ctx| f(owner, ctx))
    }

    /// Run `f` with the backend, its context and the retained-KV record.
    /// The record must describe the KV exactly whenever `f` returns.
    pub(crate) fn with_kv<R>(
        &mut self,
        f: impl FnOnce(&LlamaBackendInner, &mut LlamaContext<'_>, &mut Option<RetainedKv>) -> R,
    ) -> R {
        let retained = &mut self.retained;
        self.cell
            .with_dependent_mut(|owner, ctx| f(owner, ctx, retained))
    }

    /// Model instance this slot is bound to.
    pub(crate) fn instance(&self) -> usize {
        self.binding.instance
    }

    /// Scope of the KV this slot kept, if any (lease affinity).
    pub(crate) fn retained_scope(&self) -> Option<&ReuseScope> {
        self.retained.as_ref().map(|r| &r.scope)
    }

    /// Give an unscoped user an empty context: drop any kept KV and verify.
    pub(crate) fn ensure_clean(&mut self) -> Result<(), String> {
        if self.retained.take().is_none() {
            return Ok(());
        }
        self.clear_verified()
    }

    /// Clear KV metadata and data, reset timings and verify emptiness.
    fn clear_verified(&mut self) -> Result<(), String> {
        self.retained = None;
        self.cell.with_dependent_mut(|_owner, ctx| {
            // Metadata *and* data buffers (llama_memory_clear(mem, true)).
            ctx.clear_kv_cache();
            ctx.reset_timings();
        });
        let (min, max) = self.seq0_positions();
        if (min, max) != (-1, -1) {
            return Err(format!("KV not empty after reset: pos {min}..{max}"));
        }
        Ok(())
    }

    /// The kept KV is still exactly what its record says.
    fn retained_is_resident(&self) -> bool {
        let Some(kept) = &self.retained else {
            return false;
        };
        let last = i32::try_from(kept.tokens.len()).map_or(-1, |n| n - 1);
        kept.instance == self.binding.instance
            && kept.is_consistent()
            && last >= 0
            && self.seq0_positions() == (0, last)
    }

    fn observed_n_ctx(&self) -> u32 {
        self.cell.borrow_dependent().n_ctx()
    }

    /// KV positions of sequence 0, `(-1, -1)` when empty.
    pub(crate) fn seq0_positions(&self) -> (i32, i32) {
        let ctx = self.cell.borrow_dependent();
        (ctx.kv_cache_seq_pos_min(0), ctx.kv_cache_seq_pos_max(0))
    }
}

impl Reusable for PreparedContext {
    fn reset(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if test_hooks::take_reset_failure() {
            return Err("forced reset failure (test hook)".into());
        }
        if self.retained_is_resident() {
            self.cell
                .with_dependent_mut(|_owner, ctx| ctx.reset_timings());
        } else {
            self.clear_verified()?;
        }
        if self.observed_n_ctx() != self.binding.n_ctx {
            return Err("context shape changed".into());
        }
        Ok(())
    }
}

/// Deterministic fault injection for tests (plan regression 5).
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::Cell;

    thread_local! {
        static FAIL_RESETS: Cell<usize> = const { Cell::new(0) };
    }

    /// Make the next `n` resets *on this thread* report a failure. A lease
    /// resets on the thread that ran the request, so parallel tests never
    /// consume each other's injected failures.
    pub(crate) fn fail_next_resets(n: usize) {
        FAIL_RESETS.with(|c| c.set(n));
    }

    pub(super) fn take_reset_failure() -> bool {
        FAIL_RESETS.with(|c| match c.get() {
            0 => false,
            n => {
                c.set(n - 1);
                true
            }
        })
    }
}
