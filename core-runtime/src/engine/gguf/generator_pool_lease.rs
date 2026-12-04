//! Lease acquisition for `GgufGenerator` (sidecar of `generator_pool.rs`,
//! Section 4 Razor): the bound-instance check shared by the request lease
//! and the never-waiting lease of a speculative draft model.

use std::time::Duration;

use super::super::context_pool::{Lease, PoolError};
use super::super::generator::GgufGenerator;
use super::super::prepared_context::PreparedContext;
use super::super::prepared_context_prefix::ReuseScope;
use super::no_context;
use crate::engine::InferenceError;

impl GgufGenerator {
    /// A lease only if a slot is live right now (never waits, records no
    /// stop phase): the optional second model of a speculative request.
    #[cfg(feature = "advanced")]
    pub(in crate::engine::gguf) fn try_lease_now(&self) -> Option<Lease<'_, PreparedContext>> {
        self.acquire(&|| false, Duration::ZERO, None).ok()
    }

    pub(super) fn acquire(
        &self,
        check: &dyn Fn() -> bool,
        max_wait: Duration,
        scope: Option<&ReuseScope>,
    ) -> Result<Lease<'_, PreparedContext>, LeaseMiss> {
        let inner = self.loaded().map_err(LeaseMiss::Other)?;
        let prepared = self.pool.get().ok_or_else(|| {
            LeaseMiss::Other(InferenceError::ModelError(
                "GGUF contexts were not prepared for this model".into(),
            ))
        })?;
        // Scoped: a slot that kept this scope's KV. Unscoped: a slot with
        // no kept KV, so another scope's prefix is evicted only when needed.
        let prefer = |c: &PreparedContext| match scope {
            Some(s) => c.retained_scope() == Some(s),
            None => c.retained_scope().is_none(),
        };
        let mut lease = prepared
            .pool()
            .lease_preferring(check, max_wait, &prefer)
            .map_err(|e| match e {
                PoolError::Stopped => LeaseMiss::Pool(e),
                e => LeaseMiss::Other(no_context(e, prepared.pool().status())),
            })?;
        if !lease.get_mut().bound_to(inner) {
            lease.taint();
            return Err(LeaseMiss::Other(InferenceError::ModelError(
                "prepared context bound to another model instance".into(),
            )));
        }
        Ok(lease)
    }
}

/// Why `acquire` returned no lease.
pub(super) enum LeaseMiss {
    Pool(PoolError),
    Other(InferenceError),
}

impl LeaseMiss {
    pub(super) fn into_error(self) -> InferenceError {
        match self {
            Self::Pool(e) => InferenceError::ModelError(format!("context lease failed: {e:?}")),
            Self::Other(e) => e,
        }
    }
}
