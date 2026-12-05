//! Recovery carries a pinned artifact-set binding only when it re-verifies,
//! and a switch to an operator-pinned target refuses other bytes. Model-free.

use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::support::*;
use super::*;
use crate::engine::Model;
use crate::memory::ResourceLimits;
use crate::models::lifecycle::ArtifactSetBinding;
use crate::models::model_ops::{ModelOpError, PreparedModel};
use crate::models::ModelLoader;

/// The fake preparer, with a scripted artifact-set re-verification verdict.
pub(super) struct Rebinding {
    pub(super) inner: Arc<Fake>,
    pub(super) accept: bool,
}

impl Preparer for Rebinding {
    fn preflight(&self, path: &str) -> Result<TargetFacts, ModelOpError> {
        self.inner.preflight(path)
    }
    fn prepare_sourced(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        self.inner
            .prepare_sourced(path, id, limits, expected_sha256)
    }
    fn verify_ready(&self, model: &Arc<dyn Model>) -> Result<(), String> {
        self.inner.verify_ready(model)
    }
    fn rebind_artifact_set(
        &self,
        source: &mut ModelSource,
        binding: &ArtifactSetBinding,
    ) -> Result<(), String> {
        if !self.accept {
            return Err("scripted refusal".into());
        }
        source.artifact_set = Some(binding.clone());
        Ok(())
    }
}

fn binding() -> ArtifactSetBinding {
    ArtifactSetBinding {
        sha256: "b".repeat(64),
        manifest: Arc::from(&b"{\"pinned\":true}"[..]),
    }
}

async fn run_switch(
    lc: &Arc<ModelLifecycle>,
    prep: Arc<dyn Preparer>,
    req: ColdSwitchRequest,
) -> SwitchOutcome {
    match spawn_cold_switch(Arc::clone(lc), prep, req) {
        Ok(task) => join_switch(task).await,
        Err(refusal) => SwitchOutcome::Refused(refusal),
    }
}

/// A (bound) is replaced by a B that fails to prepare; A is restored.
async fn restored_binding(accept: bool) -> Option<ArtifactSetBinding> {
    let (lc, _limits) = lifecycle(1_000);
    let mut failing = target(300, "sha-b");
    failing.prepare_err = Some("scripted prepare failure".into());
    let fake = Fake::with(&[("a.gguf", target(400, "sha-a")), ("b.gguf", failing)]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let mut source = lc.source(a).expect("recorded");
    source.artifact_set = Some(binding());
    assert!(lc.record_source(a, source).await);
    let prep: Arc<dyn Preparer> = Arc::new(Rebinding {
        inner: Arc::clone(&fake),
        accept,
    });
    let out = run_switch(&lc, prep, request("a", a, "b.gguf", "b")).await;
    let SwitchOutcome::RolledBack {
        restored_handle, ..
    } = out
    else {
        panic!("{out:?}")
    };
    let restored = lc.source(ModelHandle::new(restored_handle)).expect("A");
    assert_eq!(restored.sha256, "sha-a", "the same verified bytes");
    restored.artifact_set
}

#[tokio::test]
async fn recovery_carries_a_binding_that_re_verifies() {
    assert_eq!(restored_binding(true).await, Some(binding()));
}

#[tokio::test]
async fn recovery_drops_a_binding_that_no_longer_verifies() {
    assert_eq!(restored_binding(false).await, None);
}

#[tokio::test]
async fn default_preparer_cannot_re_verify_so_recovery_is_unbound() {
    let (lc, _limits) = lifecycle(1_000);
    let mut failing = target(300, "sha-b");
    failing.prepare_err = Some("scripted prepare failure".into());
    let fake = Fake::with(&[("a.gguf", target(400, "sha-a")), ("b.gguf", failing)]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let mut source = lc.source(a).expect("recorded");
    source.artifact_set = Some(binding());
    assert!(lc.record_source(a, source).await);
    let out = switch(&lc, &fake, request("a", a, "b.gguf", "b")).await;
    let SwitchOutcome::RolledBack {
        restored_handle, ..
    } = out
    else {
        panic!("{out:?}")
    };
    let restored = lc.source(ModelHandle::new(restored_handle)).expect("A");
    assert_eq!(restored.artifact_set, None);
}

#[tokio::test]
async fn pinned_target_with_other_bytes_is_refused_and_a_restored() {
    let (lc, limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(400, "sha-a")),
        ("b.gguf", target(300, "sha-b")),
    ]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let req = request("a", a, "b.gguf", "b").expecting_target_sha256("sha-other".into());
    let out = switch(&lc, &fake, req).await;
    let SwitchOutcome::RolledBack { cause, .. } = out else {
        panic!("{out:?}")
    };
    assert!(cause.contains("sha256 mismatch"), "{cause}");
    assert!(!lc.is_loaded("b").await && lc.is_loaded("a").await);
    assert_eq!(limits.current_memory(), 400, "only A is charged");
}

#[tokio::test]
async fn pinned_target_with_its_bytes_switches() {
    let (lc, _limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(400, "sha-a")),
        ("b.gguf", target(300, "sha-b")),
    ]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let req = request("a", a, "b.gguf", "b").expecting_target_sha256("sha-b".into());
    let out = switch(&lc, &fake, req).await;
    assert!(matches!(out, SwitchOutcome::Switched { .. }), "{out:?}");
    fake.release("b.gguf");
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The production preparer re-verifies with the daemon's loader: unchanged
/// staged assets re-bind, a changed listed asset does not.
#[test]
fn canonical_preparer_re_verifies_staged_assets() {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["models", "tokenizers"] {
        std::fs::create_dir(dir.path().join(sub)).unwrap();
    }
    std::fs::write(dir.path().join("models/a.gguf"), b"weights").unwrap();
    std::fs::write(dir.path().join("tokenizers/t.json"), b"{}").unwrap();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "assets": [
            { "role": "weights", "path": "models/a.gguf", "size_bytes": 7, "sha256": digest(b"weights") },
            { "role": "tokenizer", "path": "tokenizers/t.json", "size_bytes": 2, "sha256": digest(b"{}") }
        ]
    }))
    .unwrap();
    let pinned = ArtifactSetBinding {
        sha256: digest(&manifest),
        manifest: Arc::from(&manifest[..]),
    };
    let prep = CanonicalPreparer {
        loader: Arc::new(ModelLoader::new(PathBuf::from(dir.path()))),
        workers: 1,
    };
    let mut source = ModelSource {
        relative_path: "models/a.gguf".into(),
        sha256: digest(b"weights"),
        backend: ModelBackend::Gguf,
        artifact_set: None,
    };
    prep.rebind_artifact_set(&mut source, &pinned)
        .expect("re-binds");
    assert_eq!(source.artifact_set, Some(pinned.clone()));
    std::fs::write(dir.path().join("tokenizers/t.json"), b"[]").unwrap();
    assert!(prep.rebind_artifact_set(&mut source, &pinned).is_err());
    assert_eq!(source.artifact_set, None, "fail closed");
}

#[tokio::test]
async fn adaptive_target_inventory_refusal_preserves_incumbent() {
    let (lc, limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(400, "sha-a")),
        ("b.gguf", target(300, "sha-b")),
    ]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let inner: Arc<dyn Preparer> = Arc::new(Rebinding {
        inner: Arc::clone(&fake),
        accept: false,
    });
    let prep = adaptive_pinned_preparer(inner, "b.gguf".into(), "sha-b".into(), binding());
    let req = request("a", a, "b.gguf", "b").expecting_target_sha256("sha-b".into());
    let out = run_switch(&lc, prep, req).await;
    assert!(matches!(
        out,
        SwitchOutcome::Refused(SwitchRefusal::Preflight(_))
    ));
    assert_eq!(lc.get_handle("a").await, Some(a));
    assert!(!lc.is_loaded("b").await);
    assert_eq!(limits.current_memory(), 400);
    assert!(fake.holders.lock().unwrap().is_empty());
}
