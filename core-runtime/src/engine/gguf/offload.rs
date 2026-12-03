//! Fail-closed GGUF GPU layer offload (#216).
//!
//! llama.cpp quietly runs on the CPU when `n_gpu_layers > 0` but no GPU
//! device is registered: a CPU-only build, or a CUDA build on a host with
//! no usable device. The daemon's environment loader already refuses that
//! request; this check also covers Rust embedding and FFI callers that set
//! `GgufConfig::n_gpu_layers` directly. A zero request is never queried and
//! keeps the exact CPU-only behavior.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use llama_cpp_2::{
    list_llama_ggml_backend_devices, llama_backend::LlamaBackend, LlamaBackendDeviceType,
};

use llama_cpp_2::model::{params::LlamaModelParams, LlamaModel};

use crate::engine::InferenceError;

use super::working_memory::{shape_for, ContextShape};
use super::GgufConfig;

/// Validate direct embedding/FFI requests before native backend initialization.
pub(super) fn validate_request(n_gpu_layers: u32, compiled: bool) -> Result<(), InferenceError> {
    if n_gpu_layers > i32::MAX as u32 {
        return Err(InferenceError::InputValidation(
            "GPU layer count must be in 0..=2147483647".into(),
        ));
    }
    if n_gpu_layers > 0 && !compiled {
        return Err(InferenceError::ModelError(
            "Native GGUF GPU inference not compiled for this platform; refusing CPU fallback".into(),
        ));
    }
    Ok(())
}

/// Refuse invalid shapes and unsupported native paths before backend init.
pub(super) fn validate_load_config(config: &GgufConfig) -> Result<(), InferenceError> {
    if config.n_ctx == 0 {
        return Err(InferenceError::InputValidation(
            "GGUF requires a nonzero context size for bounded admission".into(),
        ));
    }
    validate_request(
        config.n_gpu_layers,
        cfg!(any(
            feature = "gguf-cuda",
            all(feature = "gguf-metal", target_os = "macos")
        )),
    )
}

/// Serialize native GPU weight loading with every prepared-context allocation.
/// The post-weight check is not a pre-weight projection or hardware guarantee.
pub(super) fn load_weights(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
) -> Result<(LlamaModel, ContextShape, usize), InferenceError> {
    let _allocation = (config.n_gpu_layers > 0)
        .then(lock_gpu_allocation)
        .transpose()?;
    check(backend, config.n_gpu_layers)?;
    let params = LlamaModelParams::default().with_n_gpu_layers(config.n_gpu_layers);
    let model = LlamaModel::load_from_file(backend, path, &params)
        .map_err(|e| InferenceError::ModelError(format!("load: {e}")))?;
    let (mut shape, bytes) = shape_for(&model, config.n_ctx);
    shape.gpu_offload = config.n_gpu_layers > 0;
    if shape.gpu_offload {
        check_context_memory(bytes)?;
    }
    Ok((model, shape, bytes))
}

/// Keep the admission guard alive through native context allocation.
/// Initial pool slots and replacement/refill slots share this boundary.
pub(super) fn admit_context(
    shape: &ContextShape,
    bytes: usize,
) -> Result<Option<MutexGuard<'static, ()>>, InferenceError> {
    if !shape.gpu_offload {
        return Ok(None);
    }
    let guard = lock_gpu_allocation()?;
    check_context_memory(bytes)?;
    Ok(Some(guard))
}

/// Total initial pool demand; CPU and intentionally empty pools need no GPU check.
fn pool_demand(
    gpu_offload: bool,
    slot_bytes: usize,
    capacity: usize,
) -> Result<Option<usize>, InferenceError> {
    if !gpu_offload || capacity == 0 {
        return Ok(None);
    }
    if slot_bytes == 0 || slot_bytes == usize::MAX {
        return Err(InferenceError::ModelError(
            "unbounded GPU pool slot demand".into(),
        ));
    }
    slot_bytes
        .checked_mul(capacity)
        .filter(|bytes| *bytes != usize::MAX)
        .map(Some)
        .ok_or_else(|| InferenceError::ModelError("GPU pool demand overflow".into()))
}

/// Refuse an already-oversubscribed initial pool before creating its first slot.
/// The snapshot is advisory after releasing the guard; each actual allocation
/// still takes its own guard and checks fresh device capacity.
pub(super) fn preflight_pool(
    shape: &ContextShape,
    slot_bytes: usize,
    capacity: usize,
) -> Result<(), InferenceError> {
    if let Some(bytes) = pool_demand(shape.gpu_offload, slot_bytes, capacity)? {
        let _guard = lock_gpu_allocation()?;
        check_context_memory(bytes)?;
    }
    Ok(())
}

/// Refuse a non-zero offload request when no GPU device is present.
pub(super) fn require_offload_device(
    n_gpu_layers: u32,
    device_present: bool,
) -> Result<(), InferenceError> {
    if n_gpu_layers == 0 || device_present {
        return Ok(());
    }
    Err(InferenceError::ModelError(format!(
        "GPU offload of {n_gpu_layers} layers requested, but llama.cpp has no GPU device; \
         refusing CPU fallback"
    )))
}

/// A compiled GPU/RPC-capable backend is not proof of a registered local GPU.
/// llama.cpp can report GPU offload support through RPC alone; this local
/// CUDA/Metal offload path must see a native GPU or integrated GPU device.
fn has_registered_gpu(
    backend_supports_offload: bool,
    device_types: &[LlamaBackendDeviceType],
) -> bool {
    backend_supports_offload
        && device_types.iter().any(|kind| {
            matches!(
                kind,
                LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
            )
        })
}

/// Check a load request against the process backend's registered devices.
/// Reject unsupported requests before opening/loading the GGUF model file.
pub(super) fn check(backend: &LlamaBackend, n_gpu_layers: u32) -> Result<(), InferenceError> {
    if n_gpu_layers == 0 {
        return Ok(());
    }
    let types: Vec<_> = list_llama_ggml_backend_devices()
        .into_iter()
        .map(|device| device.device_type)
        .collect();
    require_offload_device(
        n_gpu_layers,
        has_registered_gpu(backend.supports_gpu_offload(), &types),
    )
}

/// One process-wide critical section for GG-CORE-owned native GPU allocations.
/// A model load can commit weights just as a concurrent request allocates a
/// context. Checking available VRAM under separate locks permits both callers
/// to act on a stale snapshot. Hold this gate across native model loading AND
/// the post-load context check, or across context preflight AND allocation.
///
/// This does not coordinate external GPU processes or prove that weight bytes
/// fit before llama.cpp begins loading them. That requires separate device
/// mapping and native qualification evidence.
static GPU_ALLOCATION_GATE: Mutex<()> = Mutex::new(());

pub(super) fn lock_gpu_allocation() -> Result<MutexGuard<'static, ()>, InferenceError> {
    GPU_ALLOCATION_GATE
        .lock()
        .map_err(|_| InferenceError::ModelError("GPU allocation admission mutex poisoned".into()))
}

const GPU_MIN_HEADROOM: usize = 256 * 1024 * 1024;
const GPU_HEADROOM_FRACTION: usize = 10;

/// Check GPU context demand before llama.cpp creates the KV/compute buffers.
///
/// The default llama.cpp device list can select any visible GPU. Until the
/// selected model's device mapping is separately attested, conservatively
/// require the full working set to fit on *each* eligible GPU. This also
/// refuses drivers reporting unknown or inconsistent dedicated-memory data.
/// This is a pre-allocation safety gate, not a promise that external processes
/// cannot change free memory between sampling and allocation.
pub(super) fn check_context_memory(required_bytes: usize) -> Result<(), InferenceError> {
    let eligible: Vec<_> = list_llama_ggml_backend_devices()
        .into_iter()
        .filter(|dev| {
            matches!(
                dev.device_type,
                LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
            )
        })
        .map(|dev| (dev.memory_free, dev.memory_total))
        .collect();
    admit_gpu_working_set(required_bytes, &eligible)
}

/// Pure admission predicate, shared by native preflight and model-free tests.
///
/// Reserve the larger of 256 MiB and 10% of reported device capacity for
/// driver/runtime allocations. Missing, overflowing and oversubscribed
/// information refuses before any native context allocation. Caller-side
/// serialisation covers GG-CORE context creation races within this process.
fn admit_gpu_working_set(
    required_bytes: usize,
    device_memory: &[(usize, usize)],
) -> Result<(), InferenceError> {
    if required_bytes == 0 || required_bytes == usize::MAX || device_memory.is_empty() {
        return Err(InferenceError::ModelError(
            "GPU context admission refused: absent GPU capacity or unbounded working set".into(),
        ));
    }
    for &(free_bytes, total_bytes) in device_memory {
        let reserve = (total_bytes / GPU_HEADROOM_FRACTION).max(GPU_MIN_HEADROOM);
        let within_capacity = total_bytes > 0
            && free_bytes > 0
            && free_bytes <= total_bytes
            && required_bytes
                .checked_add(reserve)
                .is_some_and(|need| need <= free_bytes);
        if !within_capacity {
            return Err(InferenceError::ModelError(format!(
                "GPU context admission refused before allocation: estimated {required_bytes} bytes,                  device free {free_bytes} bytes, total {total_bytes} bytes;                  refusing driver-managed host-memory fallback"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "offload_tests.rs"]
mod tests;
