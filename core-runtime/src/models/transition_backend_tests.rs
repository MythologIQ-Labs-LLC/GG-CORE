//! WS2: cross-backend cold switches (GGUF to ONNX and back), rollback across
//! backends, and the S9 release policy of the operator (IPC/CLI) request.
//! Model-free: the fake preparer reports an ONNX backend and an embedding
//! model whose capabilities differ from the GGUF text-generation source.

use std::time::Duration;

use super::support::*;
use super::*;
use crate::engine::InferenceCapability;

fn gguf_profile() -> TargetProfile {
    TargetProfile {
        backend: Some(ModelBackend::Gguf),
        capabilities: vec![InferenceCapability::TextGeneration],
    }
}

fn onnx_profile() -> TargetProfile {
    TargetProfile {
        backend: Some(ModelBackend::Onnx),
        capabilities: vec![InferenceCapability::Embedding],
    }
}

#[tokio::test]
async fn gguf_to_onnx_to_gguf_reports_each_target_truthfully() {
    let (lc, limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(600, "sha-a")),
        ("e.onnx", onnx_target(300, "sha-e")),
    ]);
    let a1 = operator_load(&lc, &fake, "a.gguf", "a").await;
    let first = switch(&lc, &fake, request("a", a1, "e.onnx", "e")).await;
    let SwitchOutcome::Switched {
        to_handle, target, ..
    } = first
    else {
        panic!("{first:?}")
    };
    assert_eq!(target, onnx_profile(), "the task change is reported");
    fake.release("e.onnx");
    let e = lc.get_handle("e").await.unwrap();
    assert_eq!(e.id(), to_handle);
    assert_eq!(lc.source(e).unwrap().backend, ModelBackend::Onnx);
    assert_eq!(limits.current_memory(), 300, "A's budget was returned");

    let back = switch(&lc, &fake, request("e", e, "a.gguf", "a")).await;
    let SwitchOutcome::Switched { target, .. } = back else {
        panic!("{back:?}")
    };
    assert_eq!(target, gguf_profile());
    fake.release("a.gguf");
    let a2 = lc.get_handle("a").await.unwrap();
    assert_ne!(a1, a2, "restored A is a new instance");
    assert_eq!(lc.source(a2).unwrap().sha256, "sha-a");
    assert!(!lc.is_loaded("e").await);
    assert_eq!(limits.current_memory(), 600);
}

#[tokio::test]
async fn onnx_target_load_failure_restores_the_gguf_source() {
    let (lc, limits) = lifecycle(1_000);
    let mut broken = onnx_target(300, "sha-e");
    broken.prepare_err = Some("onnx session refused the graph".into());
    let fake = Fake::with(&[("a.gguf", target(600, "sha-a")), ("e.onnx", broken)]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let out = switch(&lc, &fake, request("a", a, "e.onnx", "e")).await;
    let SwitchOutcome::RolledBack {
        cause,
        restored_handle,
        ..
    } = out
    else {
        panic!("{out:?}")
    };
    assert!(cause.contains("onnx session refused"), "{cause}");
    let restored = lc.get_handle("a").await.unwrap();
    assert_eq!(restored.id(), restored_handle);
    let source = lc.source(restored).unwrap();
    assert_eq!(
        source.backend,
        ModelBackend::Gguf,
        "the GGUF source returns"
    );
    assert_eq!(source.sha256, "sha-a");
    assert!(!lc.is_loaded("e").await);
    fake.release("a.gguf");
    assert_eq!(limits.current_memory(), 600);
}

#[tokio::test]
async fn onnx_target_failing_its_check_is_retired_before_gguf_returns() {
    let (lc, limits) = lifecycle(1_000);
    let mut sick = onnx_target(300, "sha-e");
    sick.ready_err = Some("embedding registration check failed".into());
    sick.held = false;
    let fake = Fake::with(&[("a.gguf", target(600, "sha-a")), ("e.onnx", sick)]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    let out = switch(&lc, &fake, request("a", a, "e.onnx", "e")).await;
    assert!(matches!(out, SwitchOutcome::RolledBack { .. }), "{out:?}");
    assert!(lc.is_loaded("a").await && !lc.is_loaded("e").await);
    let restored = lc.get_handle("a").await.unwrap();
    assert_eq!(lc.source(restored).unwrap().backend, ModelBackend::Gguf);
    fake.release("a.gguf");
    assert_eq!(limits.current_memory(), 600);
}

#[tokio::test]
async fn gguf_source_changed_on_disk_during_onnx_switch_fails_rollback() {
    let (lc, limits) = lifecycle(1_000);
    let mut broken = onnx_target(300, "sha-e");
    broken.prepare_err = Some("onnx session refused the graph".into());
    let fake = Fake::with(&[("a.gguf", target(600, "sha-a")), ("e.onnx", broken)]);
    let a = operator_load(&lc, &fake, "a.gguf", "a").await;
    // The recorded GGUF source is rewritten on disk after A was loaded.
    fake.set("a.gguf", target(600, "sha-REWRITTEN"));
    let out = switch(&lc, &fake, request("a", a, "e.onnx", "e")).await;
    let SwitchOutcome::RollbackFailed { rollback_error, .. } = out else {
        panic!("{out:?}")
    };
    assert!(rollback_error.contains(SOURCE_CHANGED), "{rollback_error}");
    assert!(!lc.is_loaded("a").await && !lc.is_loaded("e").await);
    fake.release("a.gguf");
    assert_eq!(limits.current_memory(), 0, "nothing substitute was loaded");
}

/// S9 (#137, owner decision 2026-12-02): the operator request always drains
/// before unloading.
#[test]
fn operator_request_always_drains_before_unload() {
    for wait_ms in [1, 1_000, 120_000] {
        let req = ColdSwitchRequest::operator(
            "a".into(),
            ModelHandle::new(7),
            "b.gguf".into(),
            "b".into(),
            Duration::from_millis(wait_ms),
        );
        assert_eq!(req.policy, ReleasePolicy::DrainBeforeUnload);
    }
    assert_eq!(ReleasePolicy::default(), ReleasePolicy::DrainBeforeUnload);
}

/// S9 (#137, owner decision 2026-12-02): under the operator policy an
/// expired wait with A held refuses the switch (`DrainTimedOut`) and A keeps
/// serving under its original handle; nothing is left unserved.
#[tokio::test]
async fn operator_request_with_expired_wait_refuses_and_keeps_a() {
    let (lc, limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(700, "sha-a")),
        ("b.gguf", target(500, "sha-b")),
    ]);
    let a = operator_load_held(&lc, &fake, "a.gguf", "a").await;
    let req = ColdSwitchRequest::operator(
        "a".into(),
        a,
        "b.gguf".into(),
        "b".into(),
        Duration::from_millis(20),
    );
    let out = switch(&lc, &fake, req).await;
    assert_eq!(
        out,
        SwitchOutcome::Refused(SwitchRefusal::DrainTimedOut { pending: 1 })
    );
    assert_eq!(lc.get_handle("a").await, Some(a), "A serves, same handle");
    assert!(!lc.is_loaded("b").await, "B was never loaded");
    assert_eq!(limits.current_memory(), 700, "no double charge");
    assert!(lc.releasing_models().is_empty(), "A not handed to release");
}

/// The former baseline variant still has its documented outage semantics
/// (kept for its mechanics; no longer reachable from the operator path).
#[tokio::test]
async fn unload_then_wait_variant_with_expired_wait_is_release_pending() {
    let (lc, limits) = lifecycle(1_000);
    let fake = Fake::with(&[
        ("a.gguf", target(700, "sha-a")),
        ("b.gguf", target(500, "sha-b")),
    ]);
    let a = operator_load_held(&lc, &fake, "a.gguf", "a").await;
    let mut req = request("a", a, "b.gguf", "b");
    req.release_wait = Duration::from_millis(20);
    assert_eq!(req.policy, ReleasePolicy::UnloadThenWait);
    let out = switch(&lc, &fake, req).await;
    assert_eq!(
        out,
        SwitchOutcome::ReleasePending {
            from_handle: a.id(),
            pending: 1
        }
    );
    assert!(!lc.is_loaded("a").await && !lc.is_loaded("b").await);
    assert_eq!(limits.current_memory(), 700, "no double charge");
    fake.release("a.gguf");
    assert_eq!(
        lc.wait_released("a", Duration::from_secs(2)).await,
        (true, 0)
    );
}
