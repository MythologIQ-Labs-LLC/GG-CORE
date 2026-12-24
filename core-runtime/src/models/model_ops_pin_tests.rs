//! Artifact-pin load refusal paths, model-free: a fake inner preparer over
//! a staged temp tree; the manifest read and the binding are the real ones.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::engine::{
    InferenceCapability, InferenceConfig, InferenceEngine, InferenceError, InferenceInput,
    InferenceOutput,
};
use crate::models::lifecycle::{ModelBackend, ModelLifecycle};
use crate::models::registry::{ModelHandle, ModelRegistry};

const WEIGHTS: &[u8] = b"pinned fixture weights";
const TARGET: &str = "models/w.gguf";

fn digest_of(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

struct Stub;

#[async_trait::async_trait]
impl Model for Stub {
    fn model_id(&self) -> &str {
        "stub"
    }
    fn capabilities(&self) -> &[InferenceCapability] {
        &[InferenceCapability::TextGeneration]
    }
    fn memory_usage(&self) -> usize {
        1
    }
    async fn infer(
        &self,
        _: &InferenceInput,
        _: &InferenceConfig,
    ) -> Result<InferenceOutput, InferenceError> {
        Err(InferenceError::ModelError("stub".into()))
    }
    async fn unload(&mut self) -> Result<(), InferenceError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Records every path it "loads"; every source is the staged weights.
#[derive(Default)]
struct Inner {
    prepared: Mutex<Vec<String>>,
}

impl Inner {
    fn loads(&self) -> Vec<String> {
        self.prepared.lock().unwrap().clone()
    }
}

impl Preparer for Inner {
    fn preflight(&self, _: &str) -> Result<TargetFacts, ModelOpError> {
        Ok(TargetFacts { size_bytes: 1 })
    }
    fn prepare_sourced(
        &self,
        path: &str,
        id: Option<String>,
        _: Option<&ResourceLimits>,
        _: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), ModelOpError> {
        self.prepared.lock().unwrap().push(path.to_string());
        let id = id.unwrap_or_else(|| path.into());
        let source = ModelSource {
            relative_path: path.into(),
            sha256: digest_of(WEIGHTS),
            backend: ModelBackend::Gguf,
            artifact_set: None,
        };
        Ok((PreparedModel::for_test(&id, Arc::new(Stub), None), source))
    }
}

fn manifest_naming(path: &str) -> Vec<u8> {
    let asset = json!({ "role": "weights", "path": path,
        "size_bytes": WEIGHTS.len(), "sha256": digest_of(WEIGHTS) });
    serde_json::to_vec(&json!({ "schema_version": 1, "assets": [asset] })).unwrap()
}

/// `models/w.gguf` and `models/other.gguf` hold the weights;
/// `models/set.json` holds `manifest`.
fn stage(manifest: &[u8]) -> (tempfile::TempDir, Arc<ModelLoader>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join(TARGET), WEIGHTS).unwrap();
    std::fs::write(dir.path().join("models/other.gguf"), WEIGHTS).unwrap();
    std::fs::write(dir.path().join("models/set.json"), manifest).unwrap();
    std::fs::write(dir.path().join("set.json"), manifest).unwrap();
    let loader = Arc::new(ModelLoader::new(PathBuf::from(dir.path())));
    (dir, loader)
}

fn pinned(loader: &Arc<ModelLoader>, path: &str, sha: &str) -> (Arc<Inner>, Arc<dyn Preparer>) {
    let inner = Arc::new(Inner::default());
    let pin = ArtifactPin {
        manifest_path: path.into(),
        sha256: sha.into(),
    };
    let base = Arc::clone(&inner) as Arc<dyn Preparer>;
    let prep = pinned_preparer(base, Arc::clone(loader), TARGET, Some(pin));
    (inner, prep)
}

fn load(prep: &Arc<dyn Preparer>, path: &str) -> Result<ModelSource, ModelOpError> {
    prep.prepare_sourced(path, Some("w".into()), None, None)
        .map(|(_, source)| source)
}

#[test]
fn matching_pin_binds_the_loaded_source() {
    let manifest = manifest_naming(TARGET);
    let (_dir, loader) = stage(&manifest);
    let (inner, prep) = pinned(&loader, "models/set.json", &digest_of(&manifest));
    let source = load(&prep, TARGET).expect("pinned load binds");
    assert_eq!(
        source.artifact_set_sha256(),
        Some(digest_of(&manifest).as_str())
    );
    let binding = source.artifact_set.expect("binding kept for recovery");
    assert_eq!(&binding.manifest[..], &manifest[..]);
    assert_eq!(inner.loads(), vec![TARGET.to_string()]);
}

#[test]
fn wrong_or_malformed_digest_is_refused_before_the_backend_loads() {
    let manifest = manifest_naming(TARGET);
    let (_dir, loader) = stage(&manifest);
    let upper = digest_of(&manifest).to_ascii_uppercase();
    for sha in [digest_of(b"another manifest"), upper, "abc".into()] {
        let (inner, prep) = pinned(&loader, "models/set.json", &sha);
        let err = load(&prep, TARGET).expect_err("digest mismatch refused");
        assert!(err.to_string().contains("digest"), "{err}");
        assert!(inner.loads().is_empty(), "backend must not load");
    }
}

#[test]
fn manifest_outside_the_allowlist_or_missing_is_refused() {
    let manifest = manifest_naming(TARGET);
    let (_dir, loader) = stage(&manifest);
    let sha = digest_of(&manifest);
    for path in ["set.json", "../set.json", "models/missing.json", "models"] {
        let (inner, prep) = pinned(&loader, path, &sha);
        assert!(load(&prep, TARGET).is_err(), "{path} must be refused");
        assert!(inner.loads().is_empty());
    }
    let (_, prep) = pinned(&loader, "set.json", &sha);
    assert!(matches!(load(&prep, TARGET), Err(ModelOpError::Path(_))));
}

#[test]
fn oversized_manifest_is_refused() {
    let big = vec![b' '; MAX_ARTIFACT_MANIFEST_BYTES + 1];
    let (_dir, loader) = stage(&big);
    let (inner, prep) = pinned(&loader, "models/set.json", &digest_of(&big));
    let err = load(&prep, TARGET).expect_err("oversized refused");
    assert!(err.to_string().contains("byte limit"), "{err}");
    assert!(inner.loads().is_empty());
}

#[test]
fn set_naming_other_weights_refuses_the_loaded_target() {
    let manifest = manifest_naming("models/other.gguf");
    let (_dir, loader) = stage(&manifest);
    let (inner, prep) = pinned(&loader, "models/set.json", &digest_of(&manifest));
    let err = load(&prep, TARGET).expect_err("unbound set refused");
    assert!(err.to_string().contains("not bound"), "{err}");
    assert_eq!(inner.loads(), vec![TARGET.to_string()]);
}

#[test]
fn other_paths_pass_through_unbound_and_preflight_checks_the_target() {
    let manifest = manifest_naming(TARGET);
    let (_dir, loader) = stage(&manifest);
    let (_, prep) = pinned(&loader, "models/set.json", &digest_of(b"wrong"));
    let rollback = load(&prep, "models/other.gguf").expect("non-target passes");
    assert!(rollback.artifact_set.is_none());
    assert!(prep.preflight("models/other.gguf").is_ok());
    assert!(
        prep.preflight(TARGET).is_err(),
        "switch refused before unload"
    );
    let (_, good) = pinned(&loader, "models/set.json", &digest_of(&manifest));
    assert!(good.preflight(TARGET).is_ok());
}

#[test]
fn no_pin_is_the_inner_preparer_itself() {
    let (_dir, loader) = stage(b"{}");
    let inner = Arc::new(Inner::default()) as Arc<dyn Preparer>;
    let prep = pinned_preparer(Arc::clone(&inner), loader, TARGET, None);
    assert!(Arc::ptr_eq(&inner, &prep));
}

fn lifecycle() -> Arc<ModelLifecycle> {
    let engine = Arc::new(InferenceEngine::new(4096));
    Arc::new(ModelLifecycle::new(Arc::new(ModelRegistry::new()), engine))
}

#[tokio::test]
async fn operator_load_registers_nothing_on_refusal_and_records_the_binding() {
    use crate::models::transition::load_operated;
    let manifest = manifest_naming(TARGET);
    let (_dir, loader) = stage(&manifest);
    let wait = Duration::from_secs(5);
    let lc = lifecycle();
    let (_, bad) = pinned(&loader, "models/set.json", &digest_of(b"wrong"));
    assert!(load_operated(&lc, &bad, TARGET, Some("w".into()), wait)
        .await
        .is_err());
    assert_eq!(lc.count().await, 0, "refused pin must register nothing");
    let (_, good) = pinned(&loader, "models/set.json", &digest_of(&manifest));
    let loaded = load_operated(&lc, &good, TARGET, Some("w".into()), wait)
        .await
        .expect("pinned load");
    let source = lc
        .source(ModelHandle::new(loaded.handle_id))
        .expect("source");
    assert_eq!(
        source.artifact_set_sha256(),
        Some(digest_of(&manifest).as_str())
    );
}
