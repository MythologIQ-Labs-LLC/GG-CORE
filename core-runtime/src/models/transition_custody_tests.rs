//! Per-instance custody binding (#50 gap 1). Model-free (fake preparer):
//! a handle is custody-verified only while a verified operator source is
//! recorded for exactly that handle; embedded loads and bypass replacements
//! are not, and a switch target inherits nothing from the model it replaced.

use std::sync::Arc;

use super::support::*;
use super::*;
use crate::engine::InferenceEngine;
use crate::models::capability_snapshot::capability_snapshot;
use crate::models::ModelMetadata;

fn meta(name: &str) -> ModelMetadata {
    ModelMetadata {
        name: name.into(),
        size_bytes: 100,
    }
}

/// `(model_id, custody_verified)` from the daemon's capability snapshot.
async fn custody(lc: &ModelLifecycle, engine: &InferenceEngine) -> Vec<(String, bool)> {
    let snap = capability_snapshot(lc, engine, true).await;
    snap.loaded
        .into_iter()
        .map(|m| (m.model_id, m.custody_verified))
        .collect()
}

#[tokio::test]
async fn operator_load_is_verified_and_embedded_load_is_not() {
    let (lc, _limits, engine) = lifecycle_with_engine(1_000);
    let fake = Fake::with(&[("a.gguf", target(300, "sha-a"))]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let e = lc
        .load("e".into(), meta("e"), Arc::new(Weights(100)))
        .await
        .unwrap();
    assert_eq!(
        custody(&lc, &engine).await,
        vec![("a".to_string(), true), ("e".to_string(), false)]
    );
    let mut seen = Vec::new();
    lc.inspect_registered_models(&engine, |id, handle, _, source| {
        seen.push((id.to_string(), handle, source.map(|s| s.sha256.clone())));
    })
    .await;
    seen.sort_by(|x, y| x.0.cmp(&y.0));
    assert_eq!(
        seen,
        vec![
            ("a".to_string(), a, Some("sha-a".to_string())),
            ("e".to_string(), e, None),
        ]
    );
}

#[tokio::test]
async fn bypass_replacement_of_a_verified_model_is_not_verified() {
    let (lc, _limits, engine) = lifecycle_with_engine(1_000);
    let fake = Fake::with(&[("a.gguf", target(300, "sha-a"))]);
    let old = operator_load(&lc, &fake, "a.gguf", "a").await;
    let source = lc.source(old).expect("recorded");
    // An embedded caller unloads A and loads different weights as "a".
    lc.unload("a").await.unwrap();
    let new = lc
        .load("a".into(), meta("a"), Arc::new(Weights(100)))
        .await
        .unwrap();
    assert_ne!(old, new);
    assert_eq!(custody(&lc, &engine).await, vec![("a".to_string(), false)]);
    // The old record can neither survive nor be re-attached to the old handle.
    assert!(lc.source(new).is_none());
    assert!(!lc.record_source(old, source).await);
    assert_eq!(custody(&lc, &engine).await, vec![("a".to_string(), false)]);
}

#[tokio::test]
async fn switch_target_is_verified_by_its_own_source() {
    let (lc, _limits, engine) = lifecycle_with_engine(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(400, "sha-a")),
        ("b.gguf", target(300, "sha-b")),
    ]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let out = switch(&lc, &fake, request("a", a, "b.gguf", "b")).await;
    let SwitchOutcome::Switched { to_handle, .. } = out else {
        panic!("{out:?}")
    };
    fake.release("b.gguf");
    assert_eq!(custody(&lc, &engine).await, vec![("b".to_string(), true)]);
    let b = lc.get_handle("b").await.expect("b loaded");
    assert_eq!(b.id(), to_handle);
    assert_eq!(lc.source(b).expect("b source").sha256, "sha-b");
}

#[tokio::test]
async fn a_source_without_a_digest_is_not_verified() {
    let (lc, _limits, engine) = lifecycle_with_engine(1_000);
    let e = lc
        .load("e".into(), meta("e"), Arc::new(Weights(100)))
        .await
        .unwrap();
    let empty = ModelSource {
        relative_path: "models/e.gguf".into(),
        sha256: String::new(),
        backend: ModelBackend::Gguf,
        artifact_set_sha256: None,
    };
    assert!(lc.record_source(e, empty).await);
    assert_eq!(custody(&lc, &engine).await, vec![("e".to_string(), false)]);
}
