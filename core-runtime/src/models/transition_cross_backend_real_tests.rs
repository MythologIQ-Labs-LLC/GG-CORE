//! WS2 real-model cross-backend cold switch, in-process: the real Qwen GGUF
//! fixture to the committed tiny ONNX embedder and back, through the
//! canonical admitted loader (ONNX manifest and sha256), then a broken ONNX
//! target whose failure must restore the GGUF source from its verified
//! bytes. Skips cleanly without either fixture; `GG_CORE_REQUIRE_REAL_MODEL=1`
//! makes a missing GGUF fail, as in the other real-model tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::engine::gguf::test_fixture;
use crate::engine::InferenceEngine;
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::{ModelLoader, ModelRegistry};

const GGUF: &str = "models/source.gguf";
const ONNX: &str = "models/tiny-embedder/model.onnx";
const BROKEN: &str = "models/broken-embedder/model.onnx";

/// The committed tiny embedder (`tests/fixtures/models/onnx`), or skip.
fn onnx_fixture() -> Option<PathBuf> {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/models/onnx/tiny-embedder");
    let present = dir.join("model.onnx").is_file() && dir.join("tokenizer.json").is_file();
    if !present {
        eprintln!("SKIP: committed ONNX fixture not present at {dir:?}");
    }
    present.then_some(dir)
}

/// Stage a fixture under the private base without modifying the original.
fn link_or_copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().expect("parent")).expect("model dir");
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).expect("copy fixture");
    }
}

/// An ONNX embedder directory with its model-specific, digest-bearing
/// manifest. `graph: None` stages bytes that are not an ONNX graph.
fn stage_onnx(base: &Path, rel: &str, graph: Option<&Path>, tokenizer: &Path) {
    let model = base.join(rel);
    match graph {
        Some(graph) => link_or_copy(graph, &model),
        None => {
            std::fs::create_dir_all(model.parent().expect("parent")).expect("model dir");
            std::fs::write(&model, b"this is not an onnx graph").expect("broken graph");
        }
    }
    link_or_copy(tokenizer, &model.with_file_name("tokenizer.json"));
    let sha = crate::models::integrity::file_sha256_hex(&model).expect("digest");
    let size = std::fs::metadata(&model).expect("size").len();
    let manifest = format!(
        r#"{{"model_id":"tiny-embedder","name":"tiny-embedder","version":"1.0.0",
        "capabilities":["embedding"],"sha256":"{sha}","size_bytes":{size},
        "architecture":"onnx","license":"MIT"}}"#
    );
    std::fs::write(model.with_file_name("model.onnx.manifest.json"), manifest).expect("manifest");
}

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

    /// The operator (IPC/CLI) switch: canonical preparer, baseline policy.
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

/// A private, canonical base path holding the GGUF and both ONNX targets.
fn staged(gguf: &Path, onnx: &Path) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("private base");
    let base = std::fs::canonicalize(dir.path()).expect("canonical base");
    link_or_copy(gguf, &base.join(GGUF));
    let tokenizer = onnx.join("tokenizer.json");
    stage_onnx(&base, ONNX, Some(&onnx.join("model.onnx")), &tokenizer);
    stage_onnx(&base, BROKEN, None, &tokenizer);
    (dir, base)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_gguf_to_onnx_to_gguf_and_rollback_from_a_broken_onnx() {
    let _serial = test_fixture::serial();
    let (Some(gguf), Some(onnx)) = (test_fixture::real_model(), onnx_fixture()) else {
        return;
    };
    let (_dir, base) = staged(gguf, &onnx);
    let rig = Rig::new(&base);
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
