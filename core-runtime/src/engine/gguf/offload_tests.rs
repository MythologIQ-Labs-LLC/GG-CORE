//! Offload refusal tests (#216).

use crate::engine::InferenceError;

/// A CPU-only build must refuse an in-process offload request before any
/// model file is opened, rather than silently running on the CPU.
#[cfg(not(any(
    feature = "gguf-cuda",
    all(feature = "gguf-metal", target_os = "macos")
)))]
#[test]
fn cpu_only_build_refuses_direct_offload_before_loading() {
    let config = super::super::GgufConfig {
        n_ctx: 512,
        n_threads: 1,
        n_gpu_layers: 1,
        ..Default::default()
    };
    let missing = std::path::Path::new("no-such-dir/never-opened.gguf");
    match super::super::backend::LlamaBackendInner::load(missing, &config) {
        Err(InferenceError::ModelError(m)) => {
            assert!(m.contains("refusing CPU fallback"), "{m}")
        }
        Err(other) => panic!("wrong refusal: {other:?}"),
        Ok(_) => panic!("CPU-only build accepted GPU offload"),
    }
}

const MIB: usize = 1024 * 1024;
const GIB: usize = 1024 * MIB;

#[test]
fn gpu_context_preflight_refuses_driver_paging_before_allocation() {
    // The previously observed 4M-context case requested ~46,875 MiB of KV
    // on a 16 GiB CUDA card, with the driver paging into system RAM.
    let required = 46_875 * MIB;
    let device = [(15 * GIB, 16 * GIB)];
    assert!(super::admit_gpu_working_set(required, &device).is_err());
}

#[test]
fn gpu_preflight_reserves_driver_headroom_but_accepts_bounded_context() {
    assert!(super::admit_gpu_working_set(GIB, &[(12 * GIB, 16 * GIB)]).is_ok());
    assert!(super::admit_gpu_working_set(12 * GIB, &[(12 * GIB, 16 * GIB)]).is_err());
}

#[test]
fn gpu_preflight_refuses_missing_invalid_or_overflowed_device_readings() {
    for snapshot in [
        vec![],
        vec![(0, 16 * GIB)],
        vec![(16 * GIB, 0)],
        vec![(17 * GIB, 16 * GIB)],
    ] {
        assert!(super::admit_gpu_working_set(GIB, &snapshot).is_err());
    }
    assert!(super::admit_gpu_working_set(0, &[(15 * GIB, 16 * GIB)]).is_err());
    assert!(super::admit_gpu_working_set(usize::MAX, &[(15 * GIB, 16 * GIB)]).is_err());
}

#[test]
fn gpu_preflight_requires_all_eligible_devices_to_fit_until_pinned() {
    assert!(super::admit_gpu_working_set(GIB, &[(12 * GIB, 16 * GIB), (2 * GIB, 8 * GIB)]).is_ok());
    assert!(
        super::admit_gpu_working_set(3 * GIB, &[(12 * GIB, 16 * GIB), (2 * GIB, 8 * GIB)]).is_err()
    );
}

#[test]
fn cpu_model_does_not_invoke_gpu_memory_gate() {
    // The backend calls GPU preflight only when shape.gpu_offload is true.
    let cpu = super::super::working_memory::ContextShape::new(4096);
    assert!(!cpu.gpu_offload);
}

#[test]
fn gpu_weight_loading_and_context_creation_share_one_admission_gate() {
    // This is the same global guard both native call sites acquire. A second
    // caller cannot make a concurrent allocation decision while it is held.
    let loading = super::lock_gpu_allocation().expect("native GPU allocation lock");
    assert!(matches!(
        super::GPU_ALLOCATION_GATE.try_lock(),
        Err(std::sync::TryLockError::WouldBlock)
    ));
    drop(loading);
    // Releasing the load guard permits a context to acquire the same gate.
    let _context = super::lock_gpu_allocation().expect("context allocation lock");
}

#[test]
fn direct_gpu_request_obeys_compiled_path_and_signed_range() {
    use super::validate_request;

    assert!(validate_request(0, false).is_ok());
    assert!(validate_request(0, true).is_ok());
    assert!(validate_request(1, false).is_err());
    assert!(validate_request(1, true).is_ok());
    assert!(validate_request(i32::MAX as u32, true).is_ok());
    for layers in [i32::MAX as u32 + 1, u32::MAX] {
        for compiled in [false, true] {
            assert!(matches!(
                validate_request(layers, compiled),
                Err(InferenceError::InputValidation(_))
            ));
        }
    }
}

#[test]
fn direct_out_of_range_offload_refuses_before_model_access() {
    let config = super::super::GgufConfig {
        n_gpu_layers: u32::MAX,
        ..Default::default()
    };
    let dir = tempfile::tempdir().expect("fixture directory");
    let missing = dir.path().join("never-created.gguf");
    match super::super::backend::LlamaBackendInner::load(&missing, &config) {
        Err(InferenceError::InputValidation(message)) => {
            assert!(message.contains("2147483647"), "{message}");
        }
        Err(other) => panic!("wrong refusal: {other:?}"),
        Ok(_) => panic!("out-of-range GPU layers accepted"),
    }
}

#[test]
fn aggregate_pool_demand_rejects_overflow_and_unknown_estimates() {
    use super::pool_demand;

    assert_eq!(pool_demand(true, GIB, 3).unwrap(), Some(3 * GIB));
    for (bytes, count) in [(0, 1), (usize::MAX, 1), (usize::MAX / 2 + 1, 2)] {
        assert!(pool_demand(true, bytes, count).is_err());
    }
}

#[test]
fn aggregate_pool_preflight_refuses_before_partial_allocation() {
    let device = [(3 * GIB, 8 * GIB)];
    let demand = super::pool_demand(true, GIB, 3).unwrap().unwrap();
    assert!(super::admit_gpu_working_set(GIB, &device).is_ok());
    assert!(super::admit_gpu_working_set(demand, &device).is_err());
    assert!(super::admit_gpu_working_set(demand, &[(4 * GIB, 8 * GIB)]).is_ok());
}

#[test]
fn cpu_and_empty_gpu_pools_bypass_device_sampling() {
    use super::super::working_memory::ContextShape;
    let cpu = ContextShape::new(1024);
    let gpu = ContextShape {
        gpu_offload: true,
        ..cpu
    };
    assert_eq!(super::pool_demand(false, usize::MAX, 3).unwrap(), None);
    assert_eq!(super::pool_demand(true, usize::MAX, 0).unwrap(), None);
    // Invalid/absent estimate cannot reach native device sampling here.
    assert!(super::preflight_pool(&cpu, usize::MAX, 3, None).is_ok());
    assert!(super::preflight_pool(&gpu, usize::MAX, 0, None).is_ok());
}

#[test]
fn flash_attention_on_without_gpu_offload_refuses_before_model_access() {
    use super::super::{FlashAttentionPolicy, GgufConfig};
    let on_cpu = GgufConfig {
        flash_attn: FlashAttentionPolicy::Enabled,
        ..Default::default()
    };
    assert!(matches!(
        super::validate_load_config(&on_cpu),
        Err(InferenceError::InputValidation(_))
    ));
    for flash_attn in [FlashAttentionPolicy::Auto, FlashAttentionPolicy::Disabled] {
        let cpu = GgufConfig {
            flash_attn,
            ..Default::default()
        };
        assert!(super::validate_load_config(&cpu).is_ok());
    }
    let dir = tempfile::tempdir().expect("fixture directory");
    let missing = dir.path().join("never-created.gguf");
    match super::super::backend::LlamaBackendInner::load(&missing, &on_cpu) {
        Err(InferenceError::InputValidation(message)) => {
            assert!(message.contains("flash attention"), "{message}");
        }
        Err(other) => panic!("wrong refusal: {other:?}"),
        Ok(_) => panic!("flash attention `on` accepted without GPU offload"),
    }
}

#[test]
fn staging_allowance_is_charged_for_every_initial_pool_slot() {
    use super::super::offload_projection::context_with_staging;
    let device = [(4 * GIB, 8 * GIB)];
    let base = GIB;
    let slot = context_with_staging(base, 256 * MIB).unwrap();
    let old = super::pool_demand(true, base, 3).unwrap().unwrap();
    let new = super::pool_demand(true, slot, 3).unwrap().unwrap();
    assert_eq!(new, 3 * slot);
    assert!(super::admit_gpu_working_set(old, &device).is_ok());
    assert!(super::admit_gpu_working_set(new, &device).is_err());
}

#[test]
fn a_capacity_refusal_carries_the_advice_and_the_verdict_is_unchanged() {
    let device = [(3 * GIB, 8 * GIB)];
    assert!(super::admit_with_advice(GIB, &device, "; try more").is_ok());
    let refusal = super::admit_with_advice(3 * GIB, &device, "; try more").unwrap_err();
    assert!(refusal.to_string().ends_with("; try more"), "{refusal}");
}
