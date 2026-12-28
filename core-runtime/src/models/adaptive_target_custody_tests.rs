//! Model-free real inventory verification through the adaptive coordinator.
//! Only backend preparation is faked; the production loader verifies every
//! staged asset at preflight and before the target can be registered.

use std::path::PathBuf;

use super::*;
use crate::engine::Model;
use crate::memory::ResourceLimits;
use crate::models::evidence_test_fixtures::digest_of;
use crate::models::lifecycle::ArtifactSetBinding;
use crate::models::load_cause::Caused;
use crate::models::model_ops::{ModelOpError, PreparedModel};
use crate::models::ModelLoader;

const TOKENIZER: &str = "tokenizers/high.json";

struct Staged {
    inner: Arc<Fake>,
    canonical: CanonicalPreparer,
    mutate_on_prepare: Option<PathBuf>,
}

impl Preparer for Staged {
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
        self.prepare_sourced_caused(path, id, limits, expected_sha256)
            .map_err(|failed| failed.error)
    }

    fn prepare_sourced_caused(
        &self,
        path: &str,
        id: Option<String>,
        limits: Option<&ResourceLimits>,
        expected_sha256: Option<&str>,
    ) -> Result<(PreparedModel, ModelSource), Caused<ModelOpError>> {
        let prepared = self
            .inner
            .prepare_sourced_caused(path, id, limits, expected_sha256)?;
        if path == HIGH {
            if let Some(tokenizer) = &self.mutate_on_prepare {
                std::fs::write(tokenizer, b"[]").expect("change tokenizer");
            }
        }
        Ok(prepared)
    }

    fn verify_ready(&self, model: &Arc<dyn Model>) -> Result<(), String> {
        self.inner.verify_ready(model)
    }

    fn rebind_artifact_set(
        &self,
        source: &mut ModelSource,
        binding: &ArtifactSetBinding,
    ) -> Result<(), String> {
        self.canonical.rebind_artifact_set(source, binding)
    }
}

fn inventory(path: &str, bytes: &[u8], auxiliary: bool) -> ArtifactSetBinding {
    let mut assets = vec![json!({
        "role": "weights", "path": path,
        "size_bytes": bytes.len(), "sha256": digest_of(bytes)
    })];
    if auxiliary {
        assets.push(json!({
            "role": "tokenizer", "path": TOKENIZER,
            "size_bytes": 2, "sha256": digest_of(b"{}")
        }));
    }
    let manifest = serde_json::to_vec(&json!({ "schema_version": 1, "assets": assets })).unwrap();
    ArtifactSetBinding {
        sha256: digest_of(&manifest),
        manifest: Arc::from(manifest),
    }
}

/// Boot verifies actual files. The fake backend receives those same primary
/// digests and creates 300/500 byte budget charges without any model file
/// parsing. The tokenizer is not a fake verification verdict.
fn staged_rig(mutate_on_prepare: bool, backend: ModelBackend) -> (Rig, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["models", "tokenizers"] {
        std::fs::create_dir(dir.path().join(sub)).unwrap();
    }
    let (low, high) = (b"low weights", b"high weights");
    std::fs::write(dir.path().join(LOW), low).unwrap();
    std::fs::write(dir.path().join(HIGH), high).unwrap();
    std::fs::write(dir.path().join(TOKENIZER), b"{}").unwrap();
    let loader = Arc::new(ModelLoader::new(dir.path().to_path_buf()));
    let mut value = two_tiers();
    value["tiers"][0]["sha256"] = json!(digest_of(low));
    value["tiers"][1]["sha256"] = json!(digest_of(high));
    let sets = [inventory(LOW, low, false), inventory(HIGH, high, true)];
    let prep = CanonicalPreparer { loader, workers: 1 };
    for (i, set) in sets.iter().enumerate() {
        let mut source = ModelSource {
            relative_path: [LOW, HIGH][i].into(),
            sha256: [digest_of(low), digest_of(high)][i].clone(),
            backend: ModelBackend::Gguf,
            artifact_set: None,
        };
        prep.rebind_artifact_set(&mut source, set)
            .expect("boot verifies");
        assert_eq!(source.artifact_set.as_ref(), Some(set));
    }
    let mut records = [
        RecordSpec::new('a', 6_000, 100),
        RecordSpec::new('5', 9_000, 400),
    ];
    for (record, set) in records.iter_mut().zip(&sets) {
        record.artifact_set = set.sha256.clone();
    }
    let mut high_target = target(500, &digest_of(high));
    high_target.backend = backend;
    high_target.held = false;
    let mut rig = make_rig_with(
        &value,
        high_target,
        &records,
        sets.into_iter().map(Some).collect(),
    );
    rig.fake.set(LOW, target(300, &digest_of(low)));
    rig.ctx.preparer = Arc::new(Staged {
        inner: Arc::clone(&rig.fake),
        canonical: prep,
        mutate_on_prepare: mutate_on_prepare.then(|| dir.path().join(TOKENIZER)),
    });
    (rig, dir)
}

#[tokio::test]
async fn unchanged_target_has_exact_inventory_at_registration() {
    let (rig, _dir) = staged_rig(false, ModelBackend::Gguf);
    operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    let high = switched(step(&rig, &mut state, 0).await);
    let source = rig
        .lc
        .source(ModelHandle::new(high))
        .expect("registered source");
    assert_eq!(source.artifact_set, rig.ctx.loaded.tier_sets[1]);
    assert_eq!(rig.limits.current_memory(), 500);
}

#[tokio::test]
async fn changed_target_inventory_before_drain_leaves_original_resident() {
    let (rig, dir) = staged_rig(false, ModelBackend::Gguf);
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    std::fs::write(dir.path().join(TOKENIZER), b"[]").unwrap();
    let mut state = ExecutorState::new(Instant::now());
    let outcome = step(&rig, &mut state, 0).await;
    assert!(
        matches!(
            outcome,
            StepOutcome::Attempted {
                outcome: SwitchOutcome::Refused(SwitchRefusal::Preflight(_)),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(rig.lc.get_handle("low").await, Some(low));
    assert!(!rig.lc.is_loaded("high").await);
    assert_eq!(rig.limits.current_memory(), 300);
}

async fn assert_target_rolls_back(mutate: bool, backend: ModelBackend) {
    let (rig, _dir) = staged_rig(mutate, backend);
    let low = operator_load(&rig.lc, &rig.fake, LOW, "low").await;
    let mut state = ExecutorState::new(Instant::now());
    let outcome = step(&rig, &mut state, 0).await;
    let StepOutcome::Attempted {
        outcome:
            SwitchOutcome::RolledBack {
                restored_handle,
                cause,
                ..
            },
        ..
    } = outcome
    else {
        panic!("expected rollback, got {outcome:?}");
    };
    assert!(
        cause.contains("adaptive target inventory not verified"),
        "{cause}"
    );
    let restored = ModelHandle::new(restored_handle);
    assert_ne!(restored, low);
    assert_eq!(rig.lc.get_handle("low").await, Some(restored));
    assert!(!rig.lc.is_loaded("high").await);
    let source = rig.lc.source(restored).expect("restored source");
    assert_eq!(source.artifact_set, rig.ctx.loaded.tier_sets[0]);
    assert_eq!(rig.limits.current_memory(), 300);
}

#[tokio::test]
async fn target_inventory_changed_during_prepare_rolls_back_without_registration() {
    assert_target_rolls_back(true, ModelBackend::Gguf).await;
}

#[tokio::test]
async fn target_backend_mismatch_rolls_back_without_registration() {
    assert_target_rolls_back(false, ModelBackend::Onnx).await;
}
