//! Test support for the cold-switch coordinator: fake weights and a fake
//! preparer that reserves budget exactly like the canonical loader.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::preparer::source_changed;
use super::*;
use crate::engine::{InferenceCapability, InferenceEngine, Model};
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::load_cause::Caused;
use crate::models::model_ops::{ModelOpError, PreparedModel};
use crate::models::registry::ModelRegistry;

#[path = "transition_test_models.rs"]
mod models;
pub(super) use models::{Tasked, Weights};

/// One fake model file.
#[derive(Clone)]
pub(super) struct Target {
    /// On-disk size: what preflight reports and the load reserves.
    pub(super) size: u64,
    /// The backend's reported footprint after load.
    pub(super) memory: usize,
    pub(super) sha: String,
    pub(super) preflight_err: Option<String>,
    pub(super) prepare_err: Option<String>,
    pub(super) ready_err: Option<String>,
    /// Whether the fake keeps holding instances it prepares (an in-flight
    /// request stand-in) until `release` is called.
    pub(super) held: bool,
    /// Backend the fake "loader" selects, and the tasks the model serves.
    pub(super) backend: ModelBackend,
    pub(super) caps: Vec<InferenceCapability>,
}

pub(super) fn target(bytes: usize, sha: &str) -> Target {
    Target {
        size: bytes as u64,
        memory: bytes,
        sha: sha.into(),
        preflight_err: None,
        prepare_err: None,
        ready_err: None,
        held: true,
        backend: ModelBackend::Gguf,
        caps: vec![InferenceCapability::TextGeneration],
    }
}

impl Target {
    /// A fresh fake instance serving this target's capabilities.
    fn model(&self) -> Arc<dyn Model> {
        Arc::new(Tasked {
            memory: self.memory,
            caps: self.caps.clone(),
        })
    }
}

/// [`target`] for an ONNX embedding model (a GGUF-to-ONNX task change).
pub(super) fn onnx_target(bytes: usize, sha: &str) -> Target {
    let mut t = target(bytes, sha);
    t.backend = ModelBackend::Onnx;
    t.caps = vec![InferenceCapability::Embedding];
    t
}

/// Fake preparer keyed by path. It keeps a clone of every model it prepares
/// in `holders`, standing in for an in-flight request that holds it.
#[derive(Default)]
pub(super) struct Fake {
    pub(super) targets: Mutex<HashMap<String, Target>>,
    pub(super) holders: Mutex<HashMap<String, Arc<dyn Model>>>,
    /// Readiness verdict per prepared instance (keyed by `Arc` address).
    ready: Mutex<HashMap<usize, Option<String>>>,
}

fn addr(model: &Arc<dyn Model>) -> usize {
    Arc::as_ptr(model) as *const () as usize
}

impl Fake {
    pub(super) fn with(entries: &[(&str, Target)]) -> Arc<Self> {
        let fake = Self::default();
        for (path, t) in entries {
            fake.set(path, t.clone());
        }
        Arc::new(fake)
    }
    pub(super) fn set(&self, path: &str, t: Target) {
        self.targets.lock().unwrap().insert(path.into(), t);
    }
    fn get(&self, path: &str) -> Result<Target, ModelOpError> {
        let found = self.targets.lock().unwrap().get(path).cloned();
        found.ok_or_else(|| ModelOpError::Backend(format!("no such model: {path}")))
    }
    /// Stop holding the most recent instance prepared from `path`.
    pub(super) fn release(&self, path: &str) {
        self.holders.lock().unwrap().remove(path);
    }
}

impl Preparer for Fake {
    fn preflight(&self, path: &str) -> Result<TargetFacts, ModelOpError> {
        let t = self.get(path)?;
        match t.preflight_err {
            Some(e) => Err(ModelOpError::Backend(e)),
            None => Ok(TargetFacts { size_bytes: t.size }),
        }
    }
    fn prepare_sourced(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        want: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        let prepared = self.prepare_sourced_caused(path, id, limits, want);
        prepared.map_err(|failed| failed.error)
    }
    fn prepare_sourced_caused(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
        let t = self.get(path)?;
        if expected_sha256.is_some_and(|want| want != t.sha) {
            return Err(source_changed(true));
        }
        if let Some(e) = t.prepare_err {
            return Err(ModelOpError::Backend(e).into());
        }
        let guard = match limits {
            Some(l) => Some(l.reserve_resident(t.size as usize).map_err(|e| {
                ModelOpError::Lifecycle(LifecycleError::ResourceExhausted(e.to_string()))
            })?),
            None => None,
        };
        let model = t.model();
        self.ready
            .lock()
            .unwrap()
            .insert(addr(&model), t.ready_err.clone());
        if t.held {
            self.holders
                .lock()
                .unwrap()
                .insert(path.into(), Arc::clone(&model));
        }
        let id = id.unwrap_or_else(|| path.into());
        let source = ModelSource {
            relative_path: path.into(),
            sha256: t.sha.clone(),
            backend: t.backend,
            artifact_set: None,
        };
        Ok((PreparedModel::for_test(&id, model, guard), source))
    }
    fn verify_ready(&self, model: &Arc<dyn Model>) -> Result<(), String> {
        let verdict = self.ready.lock().unwrap().get(&addr(model)).cloned();
        verdict.flatten().map_or(Ok(()), Err)
    }
}

/// A budgeted lifecycle with `total` bytes.
pub(super) fn lifecycle(total: usize) -> (Arc<ModelLifecycle>, ResourceLimits) {
    let (lc, limits, _engine) = lifecycle_with_engine(total);
    (lc, limits)
}

/// [`lifecycle`] that also hands back the engine, for admission checks.
pub(super) fn lifecycle_with_engine(
    total: usize,
) -> (Arc<ModelLifecycle>, ResourceLimits, Arc<InferenceEngine>) {
    let limits = ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 10,
        max_total_memory: total,
        max_concurrent: 2,
    });
    let registry = Arc::new(ModelRegistry::new());
    let engine = Arc::new(InferenceEngine::new(4096));
    let lc =
        ModelLifecycle::new(registry, Arc::clone(&engine)).with_resource_limits(limits.clone());
    (Arc::new(lc), limits, engine)
}

/// Load `path` as `id` through the operator path (source recorded) and
/// drop the fake's hold, so only the lifecycle holds it.
pub(super) async fn operator_load(
    lc: &Arc<ModelLifecycle>,
    fake: &Arc<Fake>,
    path: &str,
    id: &str,
) -> ModelHandle {
    let handle = operator_load_held(lc, fake, path, id).await;
    fake.release(path);
    handle
}

/// [`operator_load`] that keeps the fake's hold: an in-flight request.
pub(super) async fn operator_load_held(
    lc: &Arc<ModelLifecycle>,
    fake: &Arc<Fake>,
    path: &str,
    id: &str,
) -> ModelHandle {
    let prep: Arc<dyn Preparer> = Arc::clone(fake) as Arc<dyn Preparer>;
    match load_checked(lc, &prep, path, id).await {
        Ok((handle, _)) => handle,
        Err(_) => panic!("operator load of {path} failed"),
    }
}

pub(super) fn request(
    from: &str,
    handle: ModelHandle,
    to_path: &str,
    to: &str,
) -> ColdSwitchRequest {
    ColdSwitchRequest {
        from_id: from.into(),
        expected_handle: handle,
        to_path: to_path.into(),
        to_id: to.into(),
        release_wait: Duration::from_secs(2),
        // Mechanics tests of the former baseline; operator-path tests use
        // `ColdSwitchRequest::operator` (drain before unload).
        policy: ReleasePolicy::UnloadThenWait,
        expected_to_sha256: None,
    }
}

/// Spawn a switch and await its outcome.
pub(super) async fn switch(
    lc: &Arc<ModelLifecycle>,
    fake: &Arc<Fake>,
    req: ColdSwitchRequest,
) -> SwitchOutcome {
    let prep: Arc<dyn Preparer> = Arc::clone(fake) as Arc<dyn Preparer>;
    match spawn_cold_switch(Arc::clone(lc), prep, req) {
        Ok(handle) => join_switch(handle).await,
        Err(refusal) => SwitchOutcome::Refused(refusal),
    }
}
