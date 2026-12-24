//! Native characterization only: not a production weight-admission gate.
//! Invoke explicitly in a dedicated, isolated CUDA test process.

#![cfg(feature = "gguf-cuda")]

#[path = "gguf_cuda_qual/common.rs"]
mod common;

use gg_core::engine::gguf::working_memory::{model_dims, working_memory_estimate, ContextShape};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::{params::LlamaModelParams, LlamaModel};
use llama_cpp_2::{list_llama_ggml_backend_devices, LlamaBackendDeviceType};

#[test]
#[ignore = "native GPU projection characterization; run explicitly on pinned fixture/device"]
fn no_alloc_model_metadata_characterization() {
    let path = common::verified_model_path().expect("hash-pinned fixture");
    let backend = LlamaBackend::init().expect("isolated native backend");
    let devices: Vec<_> = list_llama_ggml_backend_devices()
        .into_iter()
        .filter(|dev| matches!(dev.device_type, LlamaBackendDeviceType::Gpu))
        .collect();
    assert_eq!(devices.len(), 1, "require exactly one visible discrete GPU");
    assert!(
        backend.supports_gpu_offload(),
        "native GPU offload required"
    );
    let params = LlamaModelParams::default()
        .with_n_gpu_layers(common::ALL_LAYERS)
        .with_no_alloc(true);
    assert!(params.no_alloc());
    assert!(!params.use_mmap());
    let model =
        LlamaModel::load_from_file(&backend, path, &params).expect("no-alloc model metadata probe");
    let dims = model_dims(&model);
    assert!(
        dims.bounded().is_some(),
        "fixture must have bounded dimensions"
    );
    let small = working_memory_estimate(&dims, &ContextShape::new(1024));
    let large = working_memory_estimate(&dims, &ContextShape::new(4_000_000));
    assert!(small > 0 && small < usize::MAX);
    assert!(large > small && large < usize::MAX);
    common::report("projection.no_alloc_model_size", model.size());
    common::report("projection.context_1024_bytes", small);
    common::report("projection.context_4000000_bytes", large);
    common::report("projection.device_free_bytes", devices[0].memory_free);
    common::report("projection.device_total_bytes", devices[0].memory_total);
    common::report("projection.release_qualification", "NOT_QUALIFIED");
}
