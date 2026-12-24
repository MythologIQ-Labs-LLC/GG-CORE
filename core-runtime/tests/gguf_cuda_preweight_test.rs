//! Native pre-weight GPU admission (review note N2): an over-capacity GPU
//! load must be refused by the projection *before* llama.cpp allocates any
//! weight, and a fitting load must still pass both lines of admission.
//!
//! Built only with `gguf-cuda`; returns early unless `GG_CORE_NATIVE_CUDA=1`.
//! Written in build-first mode and NOT yet run: it is no evidence until a
//! native CUDA run records its `GPUQUAL` lines. Run alone
//! (`--test-threads=1`): the VRAM samples assume no concurrent device use.

#![cfg(feature = "gguf-cuda")]

#[path = "gguf_cuda_qual/common.rs"]
mod common;

use std::sync::Arc;

use common::{greedy, load, report, stream, vram_mib, ALL_LAYERS};

/// Far beyond a 16 GiB device's KV capacity for the pinned fixture.
const OVERSIZED_CTX: u32 = 4_000_000;
/// Diagnostic slack for driver/runtime noise between `nvidia-smi` samples.
const SLACK_MIB: u64 = 64;

fn native() -> bool {
    let on = std::env::var("GG_CORE_NATIVE_CUDA").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set GG_CORE_NATIVE_CUDA=1 on a CUDA host");
    }
    on
}

fn assert_preweight_refusal(n_gpu_layers: u32) {
    let before = vram_mib();
    let error = match load(n_gpu_layers, OVERSIZED_CTX) {
        Err(error) => error,
        Ok(_) => panic!("over-capacity GPU load admitted ({n_gpu_layers} layers)"),
    };
    let after = vram_mib();
    report(&format!("preweight.layers_{n_gpu_layers}.error"), &error);
    report(
        &format!("preweight.layers_{n_gpu_layers}.vram_mib"),
        format!("{before:?}->{after:?}"),
    );
    assert!(
        error.contains("pre-weight GPU projection refused before allocation"),
        "refused by a later stage, not the pre-weight projection: {error}"
    );
    if let (Some(before), Some(after)) = (before, after) {
        assert!(
            after <= before + SLACK_MIB,
            "VRAM grew during a pre-weight refusal: {before} -> {after} MiB"
        );
    }
}

#[test]
fn over_capacity_loads_refuse_before_any_weight_is_allocated() {
    if !native() {
        return;
    }
    assert_preweight_refusal(ALL_LAYERS);
    // Partial offload keeps the output layer and KV on the device too.
    assert_preweight_refusal(1);
    report("preweight.refusal", "PASS");
}

#[test]
fn fitting_load_passes_projection_and_post_weight_check() {
    if !native() {
        return;
    }
    let model = Arc::new(load(ALL_LAYERS, 1024).expect("fitting GPU load admitted"));
    report("preweight.fitting_vram_mib", format!("{:?}", vram_mib()));
    let run = stream(model, "Hello", greedy(8), None);
    assert!(
        run.result.is_ok() && run.tokens > 0,
        "fitting load unusable: {:?}",
        run.result
    );
    report("preweight.fitting_load", "PASS");
}
