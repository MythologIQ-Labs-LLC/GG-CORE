//! Pre-allocation reservations: concurrent loads, rollback on backend
//! failure, cancellation of an abandoned load, and deferred release while an
//! in-flight request still holds an unloaded model.

use std::sync::Arc;
use std::time::Duration;

use super::{meta, setup, Weights};
use crate::engine::Model;
use crate::memory::{ResourceLimits, ResourceLimitsConfig};
use crate::models::{
    prepare_model_admitted, register_prepared, LifecycleError, ModelLoader, ModelOpError,
    PreparedModel,
};

fn limits(total: usize) -> ResourceLimits {
    ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 10,
        max_total_memory: total,
        max_concurrent: 2,
    })
}

/// A confined models/ tree holding one invalid (non-GGUF) file of `size`.
fn invalid_model(size: usize) -> (tempfile::TempDir, ModelLoader) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/m.gguf"), vec![0u8; size]).unwrap();
    let loader = ModelLoader::new(dir.path().to_path_buf());
    (dir, loader)
}

fn is_exhausted(err: &ModelOpError) -> bool {
    matches!(
        err,
        ModelOpError::Lifecycle(LifecycleError::ResourceExhausted(_))
    )
}

#[test]
fn second_concurrent_load_is_refused_before_backend_allocation() {
    // The headroom check this replaces did not reserve: two 600-byte loads
    // under a 1000-byte budget both passed and both allocated. Now the first
    // in-flight load holds its 600 bytes while the backend runs.
    let l = limits(1_000);
    let in_flight = l.reserve_resident(600).expect("first load reserves");
    let (_dir, loader) = invalid_model(600);
    let err = prepare_model_admitted(&loader, Some(&l), "models/m.gguf", None)
        .err()
        .expect("second load must not fit");
    assert!(
        is_exhausted(&err),
        "refused by admission, not backend: {err}"
    );
    assert_eq!(l.current_memory(), 600);
    drop(in_flight);
    assert_eq!(l.current_memory(), 0);
}

#[test]
fn parallel_prepares_never_exceed_the_total() {
    let l = limits(1_000);
    let (_dir, loader) = invalid_model(600);
    let loader = Arc::new(loader);
    let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (l, loader, peak) = (l.clone(), Arc::clone(&loader), Arc::clone(&peak));
            std::thread::spawn(move || {
                let r = prepare_model_admitted(&loader, Some(&l), "models/m.gguf", None);
                peak.fetch_max(l.current_memory(), std::sync::atomic::Ordering::SeqCst);
                r.err().map(|e| is_exhausted(&e))
            })
        })
        .collect();
    for h in handles {
        // Every load fails (invalid file): either admission or backend.
        assert!(h.join().unwrap().is_some());
    }
    assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 1_000);
    assert_eq!(l.current_memory(), 0, "every reservation rolled back");
}

#[test]
fn backend_failure_after_reservation_rolls_back() {
    let l = limits(10_000);
    let (_dir, loader) = invalid_model(4_096);
    let err = prepare_model_admitted(&loader, Some(&l), "models/m.gguf", None)
        .err()
        .expect("invalid GGUF fails in the backend");
    assert!(matches!(err, ModelOpError::Backend(_)), "{err}");
    assert_eq!(l.current_memory(), 0, "reservation released on failure");
}

/// A caller may abandon a successfully loaded backend before lifecycle
/// registration while a native thread still holds a clone of that backend.
/// The preflight resident budget must follow the final Arc, not the dropped
/// PreparedModel's field order.
#[tokio::test]
async fn abandoned_prepared_load_with_external_native_holder_keeps_budget() {
    let l = limits(1_000);
    let guard = l.reserve_resident(700).unwrap();
    let model: Arc<dyn Model> = Arc::new(Weights(700));
    let native_holder = Arc::clone(&model);
    let prepared = PreparedModel::for_test("pending", model, Some(guard));

    drop(prepared);
    assert_eq!(
        l.current_memory(),
        700,
        "abandoned backend still has a holder"
    );
    assert!(
        l.reserve_resident(400).is_err(),
        "abandoned prepared model recredited memory while backend is live"
    );
    drop(native_holder);

    tokio::time::timeout(Duration::from_secs(5), async {
        while l.current_memory() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("prepared model reservation was not released on final Arc drop");
}

#[tokio::test]
async fn abandoned_prepared_load_releases_its_reservation() {
    // A caller that disconnects after backend load (cancelled IPC request)
    // drops the PreparedModel: model first, then the reservation.
    let l = limits(1_000);
    let guard = l.reserve_resident(800).unwrap();
    let prepared = PreparedModel::for_test("p", Arc::new(Weights(800)), Some(guard));
    let task = tokio::spawn(async move {
        let _held = prepared;
        std::future::pending::<()>().await;
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(l.current_memory(), 800);
    task.abort();
    let _ = task.await;
    assert_eq!(l.current_memory(), 0, "cancelled load leaks nothing");
}

#[tokio::test]
async fn registration_resizes_reservation_to_reported_footprint() {
    let (lc, limits) = setup(1_000);
    let guard = limits.reserve_resident(900).unwrap(); // file-size estimate
    let p = PreparedModel::for_test("m", Arc::new(Weights(600)), Some(guard));
    let lc = Arc::new(lc);
    register_prepared(&lc, p).await.unwrap();
    assert_eq!(limits.current_memory(), 600, "shrunk to backend report");
    lc.unload("m").await.unwrap();
    assert_eq!(limits.current_memory(), 0);
}

#[tokio::test]
async fn registration_growth_beyond_total_is_refused_and_rolled_back() {
    let (lc, limits) = setup(1_000);
    let lc = Arc::new(lc);
    let guard = limits.reserve_resident(100).unwrap();
    let p = PreparedModel::for_test("m", Arc::new(Weights(2_000)), Some(guard));
    let err = register_prepared(&lc, p).await.unwrap_err();
    assert!(is_exhausted(&err), "{err}");
    assert!(!lc.is_loaded("m").await);
    assert_eq!(limits.current_memory(), 0);
}
