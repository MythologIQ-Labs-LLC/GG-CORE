//! Adaptive-speculative trait adapters over leased KV sessions (serving
//! path). The target verifies greedily; the draft model proposes greedy
//! blocks. A draft failure never fails the request: the drafter goes quiet
//! (empty blocks) and the executor falls back to target-only decoding.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use async_trait::async_trait;
use llama_cpp_2::token::LlamaToken;

use super::backend::LlamaBackendInner;
use super::speculative_lease::LeasedKv;
use crate::engine::adaptive_speculative::{
    BlockDraftModel, DraftBlock, TargetVerifier, VerificationPlan, VerificationResult,
};
use crate::engine::InferenceError;

fn lock<'a, 'p>(
    m: &'a Mutex<LeasedKv<'p>>,
) -> Result<MutexGuard<'a, LeasedKv<'p>>, InferenceError> {
    m.lock()
        .map_err(|_| InferenceError::ModelError("speculative session lock poisoned".into()))
}

/// Target model: greedy verification and single-token fallback.
pub(crate) struct LeasedTarget<'p> {
    session: Mutex<LeasedKv<'p>>,
    inner: &'p LlamaBackendInner,
}

impl<'p> LeasedTarget<'p> {
    pub(crate) fn new(session: LeasedKv<'p>, inner: &'p LlamaBackendInner) -> Self {
        Self {
            session: Mutex::new(session),
            inner,
        }
    }
}

#[async_trait]
impl TargetVerifier for LeasedTarget<'_> {
    async fn verify(
        &self,
        context: &[u32],
        draft: &DraftBlock,
        _plan: &VerificationPlan,
    ) -> Result<VerificationResult, InferenceError> {
        // The whole draft is checked; the plan window is advisory, as in
        // the library verifier. The lock is never held across an await.
        let vr = lock(&self.session)?.verify(context, &draft.tokens)?;
        Ok(match vr.correction_token {
            Some(correction) => VerificationResult::reject_at(vr.accepted_count, correction),
            None => VerificationResult::accept_all(vr.accepted_count),
        })
    }

    async fn generate_one(&self, context: &[u32]) -> Result<u32, InferenceError> {
        lock(&self.session)?.generate_one(context)
    }

    fn eos_token(&self) -> Option<u32> {
        self.inner.eos_token()
    }

    /// Every end-of-generation token, exactly as the plain decoder stops.
    fn is_stop_token(&self, token: u32) -> bool {
        i32::try_from(token).is_ok_and(|t| self.inner.model.vocab().is_eog(LlamaToken(t)))
    }
}

/// Draft model: greedy blocks from its own leased slot.
pub(crate) struct LeasedDraft<'p> {
    session: Mutex<Option<LeasedKv<'p>>>,
    failed: AtomicBool,
}

impl<'p> LeasedDraft<'p> {
    /// `None` (the draft could not be primed) starts quiet.
    pub(crate) fn new(session: Option<LeasedKv<'p>>) -> Self {
        let failed = AtomicBool::new(session.is_none());
        Self {
            session: Mutex::new(session),
            failed,
        }
    }

    fn block(&self, context: &[u32], max: usize) -> Vec<u32> {
        if self.failed.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let Ok(mut guard) = self.session.lock() else {
            self.failed.store(true, Ordering::Relaxed);
            return Vec::new();
        };
        let drafted = guard.as_mut().map(|s| s.draft_block(context, max));
        match drafted {
            Some(Ok(tokens)) => tokens,
            _ => {
                // The session tainted its lease; drop it (reset/discard) now.
                guard.take();
                self.failed.store(true, Ordering::Relaxed);
                Vec::new()
            }
        }
    }
}

#[async_trait]
impl BlockDraftModel for LeasedDraft<'_> {
    async fn draft(&self, context: &[u32], max: usize) -> Result<DraftBlock, InferenceError> {
        // No per-token log-probs: confidence runs degraded (B-21f).
        Ok(DraftBlock::from_tokens(self.block(context, max)))
    }
}
