//! Native destructor panics never credit resident budget (#219).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::resident_tests::{meta, setup, Weights};
use super::test_models::{load_held, PanickingWeights};
use crate::engine::Model;

/// An abandoned PreparedModel is also a native backend owner. The
/// private prepared reservation must survive its destructor's panic rather
/// than allowing Rust's remaining-field cleanup to credit unsafe capacity.
#[test]
fn abandoned_prepared_model_destructor_panic_retains_resident_budget() {
    let limits = crate::memory::ResourceLimits::new(crate::memory::ResourceLimitsConfig {
        max_memory_per_call: 10,
        max_total_memory: 1_000,
        max_concurrent: 1,
    });
    let started = Arc::new(AtomicBool::new(false));
    let model: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 400,
        destructor_started: Arc::clone(&started),
    });
    let guard = limits.reserve_resident(400).unwrap();
    let prepared = crate::models::PreparedModel::for_test("pending", model, Some(guard));

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop(prepared);
    }));
    assert!(
        panicked.is_err(),
        "failed native destructor must be observable"
    );
    assert!(started.load(Ordering::SeqCst));
    assert_eq!(
        limits.current_memory(),
        400,
        "aborted prepared model erroneously credited failed native destruction"
    );
    assert!(limits.reserve_resident(700).is_err());
}

/// A *refused registration* must use the same panic-safe model and
/// reservation drop boundary as a successful model unload. If a losing model's
/// native destructor panics, returning its charged bytes would be unsafe.
#[test]
fn refused_registration_destructor_panic_retains_preflight_budget() {
    let (lc, limits) = setup(1_000);
    futures::executor::block_on(lc.load(
        "duplicate".into(),
        meta("duplicate", 300),
        Arc::new(Weights(300)),
    ))
    .expect("winner registered");

    let started = Arc::new(AtomicBool::new(false));
    let model: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 400,
        destructor_started: Arc::clone(&started),
    });
    let guard = limits
        .reserve_resident(400)
        .expect("losing preflight reservation");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        futures::executor::block_on(lc.load_reserved(
            "duplicate".into(),
            meta("duplicate", 400),
            model,
            Some(guard),
        ))
    }));

    assert!(result.is_err(), "backend panic must remain observable");
    assert!(started.load(Ordering::SeqCst));
    assert_eq!(
        limits.current_memory(),
        700,
        "refusal credited failed cleanup"
    );
    assert!(
        limits.reserve_resident(400).is_err(),
        "model with incomplete destruction must not permit new admission"
    );
    // Successful registered model can still unload; the failed native
    // destructor's 400-byte charge intentionally remains fail-closed.
    futures::executor::block_on(lc.unload("duplicate")).unwrap();
    assert_eq!(limits.current_memory(), 400);
}

/// A backend destructor panic is not evidence that its memory was
/// reclaimed. The reservation must remain charged even on the idle path.
#[test]
fn direct_model_destructor_panic_never_credits_resident_budget() {
    let (lc, limits) = setup(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let model: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 600,
        destructor_started: Arc::clone(&started),
    });
    futures::executor::block_on(lc.load("panic".into(), meta("panic", 600), Arc::clone(&model)))
        .expect("model load");
    drop(model);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        futures::executor::block_on(lc.unload("panic"))
    }));
    assert!(result.is_err(), "destructor panic should remain observable");
    assert!(started.load(Ordering::SeqCst));
    assert_eq!(
        limits.current_memory(),
        600,
        "destructor panic credited capacity"
    );
    assert!(
        limits.reserve_resident(500).is_err(),
        "failed destruction admitted overlapping memory"
    );
    assert_eq!(
        lc.releasing_models().len(),
        1,
        "failed release must be visible"
    );
}

/// A panic in the background release monitor must not kill all future
/// releases. It retains the failed model's charge and drains a later model.
#[test]
fn supervised_destructor_panic_preserves_budget_and_other_model_release() {
    let (lc, limits) = setup(1_000);
    let started = Arc::new(AtomicBool::new(false));
    let model: Arc<dyn Model> = Arc::new(PanickingWeights {
        bytes: 600,
        destructor_started: Arc::clone(&started),
    });
    futures::executor::block_on(lc.load("panic".into(), meta("panic", 600), Arc::clone(&model)))
        .expect("model load");
    futures::executor::block_on(lc.unload("panic")).expect("pending model unload");
    drop(model);
    let begin = Instant::now();
    while !started.load(Ordering::SeqCst) && begin.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        started.load(Ordering::SeqCst),
        "model destructor never started"
    );
    // The panic callback runs immediately before unwind into the supervisor.
    // It must never allow charge reuse even while unwind is completing.
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        limits.current_memory(),
        600,
        "failed cleanup credited memory"
    );
    assert!(limits.reserve_resident(500).is_err());
    assert_eq!(
        lc.releasing_models().len(),
        1,
        "panic release was falsely signaled"
    );

    let healthy = futures::executor::block_on(load_held(&lc, "healthy", 200));
    futures::executor::block_on(lc.unload("healthy")).expect("healthy unload");
    drop(healthy);
    let begin = Instant::now();
    while lc.releasing_models().iter().any(|m| m.name == "healthy")
        && begin.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let remaining = lc.releasing_models();
    assert_eq!(remaining.len(), 1, "supervisor stalled on unrelated panic");
    assert_eq!(remaining[0].name, "panic");
    assert_eq!(
        limits.current_memory(),
        600,
        "healthy release not reclaimed"
    );
}
