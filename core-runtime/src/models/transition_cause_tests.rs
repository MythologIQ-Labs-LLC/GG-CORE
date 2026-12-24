//! Typed rollback cause (#137/#50 R3): only an actual digest comparison of
//! the TARGET is attributed; similar text, readiness failures and the
//! source's own restoration never are. Fake preparer plus the canonical
//! preparer over real (non-model) files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::support::*;
use super::*;
use crate::models::load_cause::LoadCause;
use crate::models::ModelLoader;

fn kind(out: &SwitchOutcome) -> Option<LoadCause> {
    match out {
        SwitchOutcome::RolledBack { kind, .. } | SwitchOutcome::RollbackFailed { kind, .. } => {
            *kind
        }
        other => panic!("not a rollback: {other:?}"),
    }
}

async fn pinned_switch(fake: &Arc<Fake>, pin: &str) -> (Arc<ModelLifecycle>, SwitchOutcome) {
    let (lc, _limits) = lifecycle(1_000);
    let a = operator_load(&lc, fake, "a.gguf", "a").await;
    let req = request("a", a, "b.gguf", "b").expecting_target_sha256(pin.into());
    let out = switch(&lc, fake, req).await;
    (lc, out)
}

fn pair(b: Target) -> Arc<Fake> {
    Fake::with(&[("a.gguf", target(400, "sha-a")), ("b.gguf", b)])
}

#[tokio::test]
async fn target_digest_mismatch_rolls_back_with_its_typed_cause() {
    let (lc, out) = pinned_switch(&pair(target(300, "sha-b")), "sha-other").await;
    assert!(matches!(out, SwitchOutcome::RolledBack { .. }), "{out:?}");
    assert_eq!(kind(&out), Some(LoadCause::DigestMismatch));
    assert!(lc.is_loaded("a").await && !lc.is_loaded("b").await);
}

#[tokio::test]
async fn identical_refusal_text_without_a_comparison_is_unattributed() {
    let mut b = target(300, "sha-b");
    b.prepare_err = Some(SOURCE_CHANGED.into());
    let (_lc, out) = pinned_switch(&pair(b), "sha-b").await;
    let SwitchOutcome::RolledBack { cause, .. } = &out else {
        panic!("{out:?}")
    };
    assert!(cause.contains(SOURCE_CHANGED), "same text: {cause}");
    assert_eq!(kind(&out), None, "text is never parsed");
}

#[tokio::test]
async fn a_readiness_failure_is_unattributed() {
    let mut b = target(300, "sha-b");
    b.ready_err = Some("scripted readiness failure".into());
    b.held = false;
    let (_lc, out) = pinned_switch(&pair(b), "sha-b").await;
    assert!(matches!(out, SwitchOutcome::RolledBack { .. }), "{out:?}");
    assert_eq!(kind(&out), None);
}

/// A's own digest refusal during restoration never becomes B's cause.
#[tokio::test]
async fn failed_restoration_reports_the_target_cause_only() {
    for (b_err, pin, want) in [
        (None, "sha-other", Some(LoadCause::DigestMismatch)),
        (Some("backend refused".to_string()), "sha-b", None),
    ] {
        let mut b = target(300, "sha-b");
        b.prepare_err = b_err;
        let fake = pair(b);
        let (lc, _limits) = lifecycle(1_000);
        let a = operator_load(&lc, &fake, "a.gguf", "a").await;
        fake.set("a.gguf", target(400, "sha-a-changed"));
        let req = request("a", a, "b.gguf", "b").expecting_target_sha256(pin.into());
        let out = switch(&lc, &fake, req).await;
        let SwitchOutcome::RollbackFailed { rollback_error, .. } = &out else {
            panic!("{out:?}")
        };
        assert!(rollback_error.contains(SOURCE_CHANGED), "{rollback_error}");
        assert_eq!(kind(&out), want, "{out:?}");
    }
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn canonical(root: &Path) -> CanonicalPreparer {
    std::fs::create_dir_all(root.join("models")).unwrap();
    CanonicalPreparer {
        loader: Arc::new(ModelLoader::new(PathBuf::from(root))),
        workers: 1,
    }
}

fn prepare_kind(prep: &CanonicalPreparer, pin: Option<&str>) -> Option<LoadCause> {
    match prep.prepare_sourced_caused("models/b.gguf", Some("b".into()), None, pin) {
        Ok(_) => panic!("non-model bytes must not load"),
        Err(failed) => failed.cause,
    }
}

/// The native tamper path of a manifest-free tier: the pin is compared
/// with the bytes the preparer hashed; the public error is unchanged.
#[test]
fn canonical_manifest_free_pin_mismatch_is_a_digest_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let prep = canonical(dir.path());
    std::fs::write(dir.path().join("models/b.gguf"), b"tampered").unwrap();
    assert_eq!(
        prepare_kind(&prep, Some(&digest(b"original"))),
        Some(LoadCause::DigestMismatch)
    );
    let public = prep.prepare_sourced("models/b.gguf", None, None, Some(&digest(b"original")));
    assert!(public.is_err_and(|e| e.to_string().contains(SOURCE_CHANGED)));
    // The right pin passes the comparison; the backend then refuses.
    assert_eq!(prepare_kind(&prep, Some(&digest(b"tampered"))), None);
}

fn write_manifest(root: &Path, sha256: &str, size_bytes: u64) {
    let manifest = serde_json::json!({
        "model_id": "b", "name": "b", "version": "1.0.0",
        "capabilities": ["text_generation"], "sha256": sha256,
        "size_bytes": size_bytes, "architecture": "gguf", "license": "MIT"
    });
    let path = root.join("models/b.gguf.manifest.json");
    std::fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// A manifest model is compared once, by the canonical load; a pin that
/// differs from the declared digest hashed nothing and is unattributed.
#[test]
fn canonical_manifest_digest_mismatch_and_its_controls() {
    let dir = tempfile::tempdir().unwrap();
    let prep = canonical(dir.path());
    std::fs::write(dir.path().join("models/b.gguf"), b"tampered").unwrap();
    let declared = digest(b"original");
    write_manifest(dir.path(), &declared, 8);
    assert_eq!(prepare_kind(&prep, None), Some(LoadCause::DigestMismatch));
    assert_eq!(
        prepare_kind(&prep, Some(&declared)),
        Some(LoadCause::DigestMismatch)
    );
    assert_eq!(prepare_kind(&prep, Some(&digest(b"other"))), None);
    write_manifest(dir.path(), &declared, 9);
    assert_eq!(prepare_kind(&prep, None), None, "size is not a digest");
}
