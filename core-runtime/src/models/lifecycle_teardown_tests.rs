//! Release ownership across runtime and lifecycle teardown (#219): resident
//! budget is credited only after the last native model holder exits.

use std::time::{Duration, Instant};

use super::resident_tests::setup;
use super::test_models::load_held;
use crate::models::registry::LoadedModelState;

/// The supervisor does not depend on Tokio being active at the unload call.
/// It keeps the budget charged while the native holder is live, then returns
/// capacity after the actual final model reference is released.
#[test]
fn without_a_runtime_release_reclaims_only_after_last_holder_drops() {
    let (lc, limits) = setup(1_000);
    let holder = futures::executor::block_on(load_held(&lc, "a", 600));
    futures::executor::block_on(lc.unload("a")).unwrap();
    assert_eq!(lc.releasing_models().len(), 1);
    assert_eq!(limits.current_memory(), 600);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        limits.current_memory(),
        600,
        "native holder still owns model"
    );

    drop(holder);
    let start = Instant::now();
    while !lc.releasing_models().is_empty() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        lc.releasing_models().is_empty(),
        "release supervisor did not drain"
    );
    assert_eq!(limits.current_memory(), 0, "model release returned budget");
}

/// Dropping a Tokio runtime aborts its async tasks but must not abort model
/// resident ownership while a detached native inference thread still holds
/// the model. The background supervisor is intentionally runtime-independent.
#[test]
fn runtime_shutdown_preserves_resident_budget_until_model_is_released() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (lc, limits) = setup(1_000);
    let holder = rt.block_on(load_held(&lc, "a", 600));
    rt.block_on(lc.unload("a")).unwrap();
    assert_eq!(limits.current_memory(), 600);
    drop(rt);

    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        limits.current_memory(),
        600,
        "runtime shutdown freed live bytes"
    );
    let tracked = lc.releasing_models();
    assert_eq!(tracked.len(), 1);
    assert_eq!(tracked[0].state, LoadedModelState::Unloading);

    drop(holder);
    let start = Instant::now();
    while !lc.releasing_models().is_empty() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        lc.releasing_models().is_empty(),
        "release failed after runtime drop"
    );
    assert_eq!(limits.current_memory(), 0);
}

/// Even dropping the lifecycle owner must not free a resident budget while
/// detached native work retains the last external model reference.
#[test]
fn lifecycle_and_runtime_teardown_keep_live_model_memory_charged() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (lc, limits) = setup(1_000);
    let holder = rt.block_on(load_held(&lc, "a", 600));
    rt.block_on(lc.unload("a")).unwrap();
    drop(lc);
    drop(rt);

    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        limits.current_memory(),
        600,
        "lifecycle teardown falsely credited resident memory"
    );
    drop(holder);
    let start = Instant::now();
    while limits.current_memory() != 0 && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        limits.current_memory(),
        0,
        "last model holder was not reclaimed"
    );
}

/// Runtime teardown may drop the lifecycle without an explicit unload.
/// A native worker can still own a model Arc. Resident capacity must remain
/// reserved until that final model holder exits, with no Tokio dependency.
#[test]
fn dropping_loaded_lifecycle_with_live_model_does_not_credit_memory_early() {
    let (lc, limits) = setup(1_000);
    let holder = futures::executor::block_on(load_held(&lc, "a", 600));
    drop(lc);
    assert_eq!(
        limits.current_memory(),
        600,
        "lifecycle drop returned a live model's resident budget"
    );
    assert!(
        limits.reserve_resident(500).is_err(),
        "released budget while another model holder was alive"
    );
    drop(holder);
    let start = Instant::now();
    while limits.current_memory() != 0 && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        limits.current_memory(),
        0,
        "lifecycle drop leaked release forever"
    );
}
