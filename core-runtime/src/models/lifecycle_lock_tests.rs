//! Native destruction never runs under the lifecycle index lock, and one
//! failed destructor never strands other residents (#219 review A1/A2).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use super::resident::retained_release_failures;
use super::resident_tests::{meta, setup, Weights};
use super::test_models::{BlockingDropWeights, PanickingWeights};
use super::{LifecycleError, ModelLifecycle};
use crate::engine::Model;

/// A refused registration whose native destructor blocks must not hold the
/// index write lock: unrelated lifecycle reads complete while it is blocked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_load_destructor_runs_outside_the_index_lock() {
    let (lc, limits) = setup(1_000);
    let lc = Arc::new(lc);
    lc.load("dup".into(), meta("dup", 100), Arc::new(Weights(100)))
        .await
        .expect("winner");
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let loser: Arc<dyn Model> = Arc::new(BlockingDropWeights {
        bytes: 300,
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(release_rx),
    });
    let refusing = {
        let lc = Arc::clone(&lc);
        tokio::task::spawn_blocking(move || {
            futures::executor::block_on(lc.load("dup".into(), meta("dup", 300), loser))
        })
    };
    started_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("loser destructor started");

    let read = tokio::time::timeout(Duration::from_secs(5), lc.count()).await;
    assert_eq!(
        read.ok(),
        Some(1),
        "index lock held during native destruction"
    );
    let write = tokio::time::timeout(
        Duration::from_secs(5),
        lc.load("other".into(), meta("other", 100), Arc::new(Weights(100))),
    )
    .await;
    assert!(write.is_ok_and(|r| r.is_ok()), "lifecycle writer blocked");

    release_tx.send(()).unwrap();
    let refused = refusing.await.unwrap();
    assert!(matches!(refused, Err(LifecycleError::AlreadyLoaded(_))));
    assert_eq!(
        limits.current_memory(),
        200,
        "loser budget returned after drop"
    );
}

/// Lifecycle teardown releases every healthy resident even when another
/// resident's destructor panics; only the failed model's budget is retained.
#[test]
fn lifecycle_teardown_drains_all_residents_past_a_destructor_panic() {
    let (lc, limits) = setup(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let panicking: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 400,
        destructor_started: Arc::clone(&started),
    });
    futures::executor::block_on(lc.load("panic".into(), meta("panic", 400), panicking))
        .expect("panicking model load");
    for id in ["h1", "h2", "h3", "h4", "h5"] {
        futures::executor::block_on(lc.load(id.into(), meta(id, 100), Arc::new(Weights(100))))
            .expect("healthy load");
    }
    assert_eq!(limits.current_memory(), 900);
    let before = retained_release_failures();

    let teardown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(lc)));

    assert!(
        teardown.is_ok(),
        "teardown must not propagate one destructor panic"
    );
    assert!(started.load(Ordering::SeqCst));
    assert_eq!(limits.current_memory(), 400, "healthy residents stranded");
    assert!(
        retained_release_failures() > before,
        "retention not recorded"
    );
}

/// An unload whose destructor panics stays observable and is counted.
#[test]
fn destructor_panic_retention_is_counted() {
    let (lc, _limits) = setup(1_000);
    let model: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 300,
        destructor_started: Arc::new(AtomicBool::new(false)),
    });
    futures::executor::block_on(lc.load("p".into(), meta("p", 300), model)).unwrap();
    let before = retained_release_failures();
    let unload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        futures::executor::block_on(lc.unload("p"))
    }));
    assert!(unload.is_err(), "destructor panic must remain observable");
    assert!(retained_release_failures() > before);
    drop::<ModelLifecycle>(lc);
}
