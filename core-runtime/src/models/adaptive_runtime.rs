//! Daemon entry for adaptive tier selection (#50 gap 6). Off by default:
//! nothing starts unless `GG_CORE_ADAPTIVE_POLICY` names a valid policy file
//! that sets `"enabled": true`. Called once at serve startup; the evaluation
//! loop stops when the given token is cancelled. Every evaluation is logged
//! on target `gg_core::adaptive` and published to the read-only
//! [`status`] cell (`adaptive_status_request`); IPC cannot steer it.

use std::sync::Arc;
use std::time::Instant;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::adaptive_controller::{AdaptiveSignals, MemoryInputs};
use super::adaptive_executor::readings::host_readings;
use super::adaptive_executor::{adaptive_step_signals, AdaptiveContext, ExecutorState};
use super::adaptive_policy::{load_adaptive_policy_from_env, AdaptivePolicyError};
use super::backend_capabilities::compiled_backend_capabilities;
use super::environment_identity::cached_environment_sha256;
use super::runtime_identity::cached_runtime_sha256;
use super::transition::CanonicalPreparer;
use super::{ModelLifecycle, ModelLoader};
use crate::engine::InferenceEngine;
use crate::memory::ResourceLimits;
use crate::scheduler::{QueuePressure, RequestQueue};

/// Load the operator policy and, when enabled, start the evaluation loop.
/// An invalid policy is an error (fail loud); unset or disabled is `None`.
pub fn start_from_env(
    loader: &Arc<ModelLoader>,
    lifecycle: &Arc<ModelLifecycle>,
    engine: &Arc<InferenceEngine>,
    queue: &Arc<RequestQueue>,
    shutdown: CancellationToken,
) -> Result<Option<JoinHandle<()>>, AdaptivePolicyError> {
    let Some(loaded) = load_adaptive_policy_from_env(loader)? else {
        status::daemon_status().clear();
        return Ok(None);
    };
    let tier_ids = loaded.policy.tiers.iter().map(|t| t.id.clone()).collect();
    status::daemon_status().configure(loaded.policy.enabled, tier_ids, loaded.policy.cooldown());
    if !loaded.policy.enabled {
        tracing::info!(target: "gg_core::adaptive", "adaptive policy loaded but disabled");
        return Ok(None);
    }
    let preparer = Arc::new(CanonicalPreparer {
        loader: Arc::clone(loader),
        workers: ResourceLimits::worker_loops(lifecycle.resource_limits()),
    });
    let readings = host_readings();
    let gpu_layers = memory::at_start(&loaded.policy, &readings);
    let ctx = AdaptiveContext {
        loaded,
        lifecycle: Arc::clone(lifecycle),
        engine: Arc::clone(engine),
        preparer,
        compiled: compiled_backend_capabilities(),
        runtime_sha256: cached_runtime_sha256().map(str::to_string),
        environment_sha256: cached_environment_sha256().map(str::to_string),
        readings,
        gpu_layers,
    };
    tracing::info!(target: "gg_core::adaptive", "adaptive tier selection enabled");
    let evaluation = run_loop(ctx, Arc::clone(queue), shutdown);
    Ok(Some(tokio::spawn(evaluation)))
}

impl crate::Runtime {
    /// [`start_from_env`] over this runtime's loader, lifecycle, engine and
    /// scheduler queue (the serve path; call before moving any field out).
    pub fn start_adaptive(
        &self,
        shutdown: CancellationToken,
    ) -> Result<Option<JoinHandle<()>>, AdaptivePolicyError> {
        start_from_env(
            &self.model_loader,
            &self.model_lifecycle,
            &self.inference_engine,
            &self.request_queue,
            shutdown,
        )
    }
}

async fn run_loop(ctx: AdaptiveContext, queue: Arc<RequestQueue>, shutdown: CancellationToken) {
    let mut state = ExecutorState::new(Instant::now());
    let mut tick = tokio::time::interval(ctx.loaded.policy.evaluate_every());
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = shutdown.cancelled() => return,
            _ = tick.tick() => {}
        }
        let pressure: QueuePressure = queue
            .adaptive_pressure(&ctx.loaded.policy.tiers, ctx.loaded.workload.is_streaming())
            .await;
        let now = Instant::now();
        let active_work = ctx
            .lifecycle
            .resource_limits()
            .map_or(usize::MAX, ResourceLimits::current_concurrent);
        let signals = AdaptiveSignals {
            now,
            queue_depth: pressure.matching,
            oldest_wait_ms: pressure.oldest_wait_ms,
            other_pending: pressure.other_pending,
            active_work,
            memory: MemoryInputs::default(),
        };
        let outcome = adaptive_step_signals(&ctx, &mut state, signals, Some(&queue)).await;
        let resident = status::resident_tier(&ctx).await;
        let memory = state.memory.report();
        status::daemon_status().record_step_with(&outcome, resident, now, memory);
        tracing::debug!(target: "gg_core::adaptive", ?outcome, queue_depth = pressure.matching, oldest_wait_ms = pressure.oldest_wait_ms, other_pending = pressure.other_pending, active_work, "adaptive evaluation");
    }
}

#[path = "adaptive_runtime_memory.rs"]
mod memory;

#[path = "adaptive_status.rs"]
pub mod status;
