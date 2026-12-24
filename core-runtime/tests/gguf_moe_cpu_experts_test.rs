//! Native MoE expert placement (`GG_CORE_MOE_EXPERTS`): with `cpu`, routed
//! experts stay in host memory while the rest of the model is offloaded.
//!
//! Built only with `gguf-cuda`; returns early unless `GG_CORE_NATIVE_CUDA=1`
//! and `GG_MOE_MODEL` names a local MoE GGUF file the operator chose. That
//! file is not hash-pinned here, so a run is characterization evidence for
//! that file only. Written in build-first mode and NOT yet run. Run alone
//! (`--test-threads=1`).

#![cfg(feature = "gguf-cuda")]

#[path = "gguf_cuda_qual/common.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{greedy, report, stream, vram_mib, ALL_LAYERS};
use gg_core::engine::gguf::{GgufConfig, GgufGenerator, MoeExpertPlacement};

fn moe_model() -> Option<PathBuf> {
    let on = std::env::var("GG_CORE_NATIVE_CUDA").is_ok_and(|v| v == "1");
    let path = std::env::var_os("GG_MOE_MODEL").map(PathBuf::from);
    match (on, path) {
        (true, Some(path)) if path.is_file() => Some(path),
        _ => {
            eprintln!("skipped: set GG_CORE_NATIVE_CUDA=1 and GG_MOE_MODEL=<moe.gguf>");
            None
        }
    }
}

fn load(path: &Path, moe_experts: MoeExpertPlacement) -> Result<GgufGenerator, String> {
    let config = GgufConfig {
        n_ctx: 1024,
        n_threads: 4,
        n_gpu_layers: ALL_LAYERS,
        n_contexts: 1,
        moe_experts,
        ..Default::default()
    };
    GgufGenerator::load("moe".into(), path, &config).map_err(|e| e.to_string())
}

/// Loading with every expert on the GPU either fits or is refused before
/// allocation with a reason; it is never an unexplained failure.
#[test]
fn gpu_placement_fits_or_refuses_with_a_reason() {
    let Some(path) = moe_model() else {
        return;
    };
    match load(&path, MoeExpertPlacement::Gpu) {
        Ok(_) => report("moe.gpu_placement", "admitted"),
        Err(error) => {
            report("moe.gpu_placement.error", &error);
            assert!(
                error.contains("pre-weight GPU projection refused"),
                "{error}"
            );
        }
    }
}

#[test]
fn cpu_expert_placement_loads_generates_and_returns_vram() {
    let Some(path) = moe_model() else {
        return;
    };
    let file_mib = std::fs::metadata(&path).expect("model metadata").len() >> 20;
    let before = vram_mib();
    let model = Arc::new(load(&path, MoeExpertPlacement::Cpu).expect("cpu-expert load"));
    let loaded = vram_mib();
    report("moe.file_mib", file_mib);
    report("moe.vram_mib", format!("{before:?}->{loaded:?}"));
    if let (Some(before), Some(loaded)) = (before, loaded) {
        assert!(
            loaded.saturating_sub(before) < file_mib,
            "expert weights appear to be on the device"
        );
    }
    let run = stream(Arc::clone(&model), "Hello", greedy(8), None);
    assert!(run.result.is_ok() && run.tokens > 0, "{:?}", run.result);
    drop(model);
    report("moe.vram_after_drop_mib", format!("{:?}", vram_mib()));
    report("moe.cpu_experts", "PASS");
}
