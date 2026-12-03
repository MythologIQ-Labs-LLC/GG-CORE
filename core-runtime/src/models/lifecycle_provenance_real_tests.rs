//! Real-GGUF negative controls for reservation provenance (#226 finding 2):
//! every way to obtain prepared contexts outside the lifecycle's own
//! admission is refused by a limits-bearing lifecycle; the admitted path is
//! the positive control. Skips on an LFS pointer unless required.

use std::sync::Arc;

use super::super::super::resident_tests::{meta, setup};
use super::super::super::LifecycleError;
use crate::engine::gguf::{test_fixture, GgufConfig, GgufGenerator};
use crate::engine::Model;
use crate::memory::{ResourceLimits, ResourceLimitsConfig, SlotAdmission};
use crate::models::{
    prepare_model_with_spec, register_prepared, ModelLoader, ModelOpError, PoolSpec,
};

const BUDGET: usize = 8 << 30;

fn cfg() -> GgufConfig {
    GgufConfig {
        n_ctx: 2048,
        n_threads: 2,
        n_gpu_layers: 0,
        n_contexts: 1,
        ..Default::default()
    }
}

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(f)
}

fn other_limits() -> ResourceLimits {
    ResourceLimits::new(ResourceLimitsConfig {
        max_memory_per_call: 1 << 30,
        max_total_memory: BUDGET,
        max_concurrent: 1,
    })
}

fn loader_for(path: &std::path::Path) -> (ModelLoader, String) {
    // The loader confines to `<base>/models/`: base is the fixture's
    // grandparent, and the request is the daemon-style `models/<file>`.
    let absolute = std::env::current_dir().expect("cwd").join(path);
    let base = absolute.parent().and_then(|d| d.parent()).expect("root");
    let name = path.file_name().and_then(|n| n.to_str()).expect("name");
    (
        ModelLoader::new(base.to_path_buf()),
        format!("models/{name}"),
    )
}

fn refused<T: std::fmt::Debug>(r: Result<T, ModelOpError>) {
    assert!(
        matches!(
            r,
            Err(ModelOpError::Lifecycle(LifecycleError::LoadFailed(_)))
        ),
        "{r:?}"
    );
}

/// Public `GgufGenerator::load`, and `load_unprepared` + `prepare_slots`
/// with the only admission a non-admitted caller could hold (`unlimited`;
/// code outside this crate cannot construct any `SlotAdmission`).
#[test]
fn public_unadmitted_constructors_are_refused_under_limits() {
    let _serial = test_fixture::serial();
    let Some(path) = test_fixture::real_model() else {
        return;
    };
    let (lifecycle, limits) = setup(BUDGET);
    block_on(async {
        let loaded = GgufGenerator::load("a".into(), path, &cfg()).expect("load");
        assert_eq!(loaded.prepared_status().map(|s| s.live), Some(1));
        let r = lifecycle
            .load("a".into(), meta("a", 0), Arc::new(loaded))
            .await;
        assert!(matches!(r, Err(LifecycleError::LoadFailed(_))), "{r:?}");

        let manual = GgufGenerator::load_unprepared("b".into(), path, &cfg()).expect("weights");
        Model::prepare_slots(&manual, 1, SlotAdmission::unlimited()).expect("prepared");
        let r = lifecycle
            .load("b".into(), meta("b", 0), Arc::new(manual))
            .await;
        assert!(matches!(r, Err(LifecycleError::LoadFailed(_))), "{r:?}");
    });
    assert_eq!(
        limits.current_memory(),
        0,
        "nothing charged after allocation"
    );
}

/// `prepare_model_with_spec(None)` and `prepare_model_with_spec(other)` are
/// refused; the lifecycle's own limits register and fully release.
#[test]
fn only_the_lifecycle_limits_admit_a_prepared_model() {
    let _serial = test_fixture::serial();
    let Some(path) = test_fixture::real_model() else {
        return;
    };
    let (lifecycle, limits) = setup(BUDGET);
    let lifecycle = Arc::new(lifecycle);
    let (loader, rel) = loader_for(path);
    let spec = PoolSpec::embedded(None);
    let prepare = |l: Option<&ResourceLimits>, id: &str| {
        prepare_model_with_spec(&loader, l, &rel, Some(id.into()), spec).expect("prepared")
    };
    let other = other_limits();
    block_on(async {
        refused(register_prepared(&lifecycle, prepare(None, "none")).await);
        refused(register_prepared(&lifecycle, prepare(Some(&other), "other")).await);
        assert_eq!((limits.current_memory(), other.current_memory()), (0, 0));

        // Detached: the real generator's admission names only its own guard,
        // never another in-limits reservation or none.
        let own = prepare(Some(&limits), "swap");
        let swapped = limits.reserve_resident(1).expect("swap");
        assert!(!own.model.slots_admitted_by(Some(&swapped)));
        assert!(!own.model.slots_admitted_by(None));
        drop((own, swapped));

        let own = prepare(Some(&limits), "own");
        let bytes = own.model.memory_usage();
        register_prepared(&lifecycle, own).await.expect("admitted");
        assert_eq!(
            limits.current_memory(),
            bytes,
            "weights plus prepared context"
        );
        lifecycle.unload("own").await.expect("unload");
    });
    assert_eq!(limits.current_memory(), 0);
}
