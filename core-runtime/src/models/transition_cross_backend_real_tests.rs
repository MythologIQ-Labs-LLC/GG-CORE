//! WS2 real-model cross-backend cold switch, in-process: the real Qwen GGUF
//! fixture to the committed tiny ONNX embedder and back, through the
//! canonical admitted loader (ONNX manifest and sha256), then a broken ONNX
//! target whose failure must restore the GGUF source from its verified
//! bytes. Fixtures: `transition_real_fixtures.rs` (an explicit `NOT RUN`
//! line when missing). The authenticated-IPC variant with real inference is
//! `ipc/server_switch_real_tests.rs`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::real_fixtures::{staged, BROKEN, GGUF, ONNX};
use super::*;
use crate::engine::gguf::test_fixture;
use crate::engine::InferenceEngine;
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::{ModelLoader, ModelRegistry};

struct Rig {
    lifecycle: Arc<ModelLifecycle>,
    loader: Arc<ModelLoader>,
}

impl Rig {
    fn new(base: &Path) -> Self {
        let limits = ResourceLimits::new(ResourceLimitsConfig {
            max_memory_per_call: 2 << 30,
            max_total_memory: 6 << 30,
            max_concurrent: 1,
        });
        let engine = Arc::new(InferenceEngine::new(8_192));
        let registry = Arc::new(ModelRegistry::new());
        let lifecycle = ModelLifecycle::new(registry, engine).with_resource_limits(limits);
        Self {
            lifecycle: Arc::new(lifecycle),
            loader: Arc::new(ModelLoader::new(base.to_path_buf())),
        }
    }

    /// Load the GGUF as `a` through the operator path (source recorded).
    async fn load_source(&self) {
        let (id, wait) = (Some("a".to_string()), Duration::from_secs(30));
        crate::models::load_model_operated(&self.lifecycle, &self.loader, GGUF, id, 1, wait)
            .await
            .expect("load the GGUF source");
    }

    /// The operator (IPC/CLI) switch: canonical preparer, production policy
    /// (drain before unload).
    async fn switch(&self, from: &str, to_path: &str, to: &str) -> SwitchOutcome {
        let handle = self.lifecycle.get_handle(from).await.expect("source");
        let prep: Arc<dyn Preparer> = Arc::new(CanonicalPreparer {
            loader: Arc::clone(&self.loader),
            workers: 1,
        });
        let wait = Duration::from_secs(60);
        let req = ColdSwitchRequest::operator(from.into(), handle, to_path.into(), to.into(), wait);
        let task = spawn_cold_switch(Arc::clone(&self.lifecycle), prep, req).expect("authority");
        join_switch(task).await
    }
}

fn switched(outcome: SwitchOutcome) -> TargetProfile {
    match outcome {
        SwitchOutcome::Switched { target, .. } => target,
        other => panic!("expected a switch, got {other:?}"),
    }
}

/// The serial guard is held by this synchronous test, never across an
/// `.await` (clippy `await_holding_lock`); the async body runs inside.
#[test]
fn real_gguf_to_onnx_to_gguf_and_rollback_from_a_broken_onnx() {
    let _serial = test_fixture::serial();
    let Some(staged) = staged("real_gguf_to_onnx_to_gguf_and_rollback_from_a_broken_onnx") else {
        return;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(cross_backend(&staged.base));
}

async fn cross_backend(base: &Path) {
    let rig = Rig::new(base);
    rig.load_source().await;

    let target = switched(rig.switch("a", ONNX, "e").await);
    assert_eq!(target.backend, Some(ModelBackend::Onnx));
    assert_eq!(target.capabilities, vec![InferenceCapability::Embedding]);

    let target = switched(rig.switch("e", GGUF, "a").await);
    assert_eq!(target.backend, Some(ModelBackend::Gguf));
    assert!(target
        .capabilities
        .contains(&InferenceCapability::TextGeneration));

    let failed = rig.switch("a", BROKEN, "x").await;
    let SwitchOutcome::RolledBack {
        restored_handle, ..
    } = failed
    else {
        panic!("a broken ONNX target must restore the GGUF source: {failed:?}")
    };
    let a = rig.lifecycle.get_handle("a").await.expect("GGUF restored");
    assert_eq!(a.id(), restored_handle);
    assert_eq!(
        rig.lifecycle.source(a).expect("source").backend,
        ModelBackend::Gguf
    );
    assert!(!rig.lifecycle.is_loaded("x").await);
    rig.lifecycle.unload("a").await.expect("final unload");
    let released = rig
        .lifecycle
        .wait_released("a", Duration::from_secs(30))
        .await;
    assert_eq!(released, (true, 0));
}
