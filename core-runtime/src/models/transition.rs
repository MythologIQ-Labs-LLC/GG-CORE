//! Conservative cold-switch transition coordinator (#137 / #153).
//!
//! Crate-private coordinator, accessed only through the #153-authorized
//! authenticated cold-switch IPC path. The switch never preempts
//! in-flight work, never hands KV state across models, never assumes memory
//! was reclaimed and never falls back silently. Plan and audit:
//! `docs/integration/V1_COLD_SWITCH_COORDINATOR_PLAN.md`.
//!
//! Order: authority → preconditions → non-disruptive preflight → close A to
//! new admissions (under the request's [`ReleasePolicy`]) → bounded wait for
//! A's real release → load B → registration check → (on failure) recover to
//! A from its recorded, re-hashed source.

// Conservative state transitions remain not release-qualified. Their
// behavioral contract is tested with model-free and real-model fixtures.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use super::lifecycle::{
    LifecycleError, ModelBackend, ModelLifecycle, ModelSource, OperationGuard, MAX_RELEASE_WAIT,
};
use super::registry::ModelHandle;
use crate::engine::InferenceCapability;

pub(crate) use close::ReleasePolicy;
pub(crate) use preparer::{CanonicalPreparer, Preparer, TargetFacts, SOURCE_CHANGED};

/// One operator request to switch the serving model from A to B.
#[derive(Debug, Clone)]
pub(crate) struct ColdSwitchRequest {
    pub(crate) from_id: String,
    /// The exact instance the operator observed; a replacement is refused.
    pub(crate) expected_handle: ModelHandle,
    pub(crate) to_path: String,
    pub(crate) to_id: String,
    /// Bound on waiting for A's in-flight requests to release its memory.
    pub(crate) release_wait: Duration,
    /// How A is closed while requests hold it. Not on the wire: the IPC path
    /// always uses the production policy, drain before unload (S9 decision).
    pub(crate) policy: ReleasePolicy,
}

impl ColdSwitchRequest {
    /// The operator (IPC/CLI) request. The release policy is always the
    /// production policy, [`ReleasePolicy::DrainBeforeUnload`] (S9 owner
    /// decision 2026-12-02); it is not selectable by a client.
    pub(crate) fn operator(
        from_id: String,
        expected_handle: ModelHandle,
        to_path: String,
        to_id: String,
        release_wait: Duration,
    ) -> Self {
        Self {
            from_id,
            expected_handle,
            to_path,
            to_id,
            release_wait,
            policy: ReleasePolicy::DrainBeforeUnload,
        }
    }
}

/// What the switch actually loaded as B: the backend recorded with B's
/// verified source and the loaded model's own capabilities. A switch may
/// change the served task (GGUF text generation to ONNX embedding, say);
/// reporting it keeps that change explicit rather than implied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TargetProfile {
    pub(crate) backend: Option<ModelBackend>,
    pub(crate) capabilities: Vec<InferenceCapability>,
}

/// Why a switch was refused before anything changed (A still serving).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SwitchRefusal {
    Busy,
    NotLoaded,
    StaleHandle,
    /// A was not loaded by an operator path, so it has no verified source.
    UnknownSource,
    SameModel,
    TargetLoaded,
    WaitTooLong,
    Preflight(String),
    /// Budget estimate (re-checked at load): B cannot fit even after A's release.
    OverBudget {
        needed: u64,
        available: u64,
    },
    /// Drain-before-unload only: `pending` in-flight leases on A did not end
    /// within the wait. The fence is lifted; A is registered and serving
    /// under its original handle, and B was never loaded.
    DrainTimedOut {
        pending: usize,
    },
}

/// The truthful end state of a switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SwitchOutcome {
    /// B is registered after A released; serving readiness is not verified.
    /// IPC must report loaded_unverified until a task-appropriate smoke.
    Switched {
        from_handle: u64,
        to_handle: u64,
        release_ms: u128,
        load_ms: u128,
        target: TargetProfile,
    },
    /// Nothing changed; A still serves.
    Refused(SwitchRefusal),
    /// A is unloaded and still draining; B was not loaded (an outage: #153).
    ReleasePending { from_handle: u64, pending: usize },
    /// B failed; A serves again as a new instance from its verified source.
    RolledBack { cause: String, restored_handle: u64 },
    /// B failed and A could not be restored: neither model serves.
    RollbackFailed {
        cause: String,
        rollback_error: String,
    },
    /// The switch task ended abnormally; read the model listing for the state.
    Unknown { reason: String },
}

/// Take the operator authority and run the switch in its own task, so a
/// dropped caller cannot interrupt it midway or leave the authority held.
pub(crate) fn spawn_cold_switch(
    lifecycle: Arc<ModelLifecycle>,
    prep: Arc<dyn Preparer>,
    request: ColdSwitchRequest,
) -> Result<JoinHandle<SwitchOutcome>, SwitchRefusal> {
    let guard = lifecycle.try_begin_operation().ok_or(SwitchRefusal::Busy)?;
    Ok(tokio::spawn(run(lifecycle, prep, request, guard)))
}

/// Await a spawned switch; an abnormal end is reported as unknown state.
pub(crate) async fn join_switch(handle: JoinHandle<SwitchOutcome>) -> SwitchOutcome {
    handle.await.unwrap_or_else(|e| SwitchOutcome::Unknown {
        reason: format!(
            "switch task ended abnormally ({e}); the state is unknown: read the model \
             listing (loaded and unloading instances)"
        ),
    })
}

async fn run(
    lifecycle: Arc<ModelLifecycle>,
    prep: Arc<dyn Preparer>,
    req: ColdSwitchRequest,
    _authority: OperationGuard,
) -> SwitchOutcome {
    let source = match preconditions(&lifecycle, &req).await {
        Ok(source) => source,
        Err(refusal) => return SwitchOutcome::Refused(refusal),
    };
    if let Err(refusal) = preflight(&lifecycle, &prep, &req, &source).await {
        return SwitchOutcome::Refused(refusal);
    }
    if let Err(outcome) = close::close_a(&lifecycle, &req).await {
        return outcome;
    }
    let released_at = Instant::now();
    let (released, pending) = lifecycle
        .wait_released(&req.from_id, req.release_wait)
        .await;
    if !released {
        return SwitchOutcome::ReleasePending {
            from_handle: req.expected_handle.id(),
            pending,
        };
    }
    let release_ms = released_at.elapsed().as_millis();
    let loading = Instant::now();
    match load_checked(&lifecycle, &prep, &req.to_path, &req.to_id).await {
        Ok((to, target)) => SwitchOutcome::Switched {
            from_handle: req.expected_handle.id(),
            to_handle: to.id(),
            release_ms,
            load_ms: loading.elapsed().as_millis(),
            target,
        },
        Err(failure) => recover::recover(&lifecycle, &prep, &req, &source, failure).await,
    }
}

#[path = "transition_checks.rs"]
mod checks;
use checks::{preconditions, preflight};

#[path = "transition_close.rs"]
mod close;

#[path = "transition_preparer.rs"]
mod preparer;

#[path = "transition_load.rs"]
mod load;
pub(crate) use load::load_operated;
use load::{load_checked, prepare, LoadFailure};

#[path = "transition_recover.rs"]
mod recover;

#[cfg(test)]
#[path = "transition_test_support.rs"]
mod support;

#[cfg(test)]
#[path = "transition_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "transition_recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "transition_release_pending_tests.rs"]
mod release_pending_tests;

#[cfg(test)]
#[path = "transition_fence_tests.rs"]
mod fence_tests;

#[cfg(test)]
#[path = "transition_backend_tests.rs"]
mod backend_tests;

#[cfg(test)]
#[path = "transition_custody_tests.rs"]
mod custody_tests;

#[cfg(all(test, feature = "gguf", feature = "onnx"))]
#[path = "transition_real_fixtures.rs"]
pub(crate) mod real_fixtures;

#[cfg(all(test, feature = "gguf", feature = "onnx"))]
#[path = "transition_cross_backend_real_tests.rs"]
mod cross_backend_real_tests;

#[cfg(all(test, feature = "gguf"))]
#[path = "transition_real_tests.rs"]
mod real_tests;
