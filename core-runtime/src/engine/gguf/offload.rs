//! Fail-closed GGUF GPU layer offload (#216).
//!
//! llama.cpp quietly runs on the CPU when `n_gpu_layers > 0` but no GPU
//! device is registered: a CPU-only build, or a CUDA build on a host with
//! no usable device. The daemon's environment loader already refuses that
//! request; this check also covers Rust embedding and FFI callers that set
//! `GgufConfig::n_gpu_layers` directly. A zero request is never queried and
//! keeps the exact CPU-only behavior.

use std::path::Path;
use std::sync::MutexGuard;

use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::model::LlamaModel;

use crate::engine::gpu_admission;
#[cfg(test)]
use crate::engine::gpu_admission::GPU_ALLOCATION_GATE;
use crate::engine::InferenceError;
use crate::telemetry::load_phase::timed;

use super::working_memory::ContextShape;
use super::GgufConfig;

#[path = "offload_devices.rs"]
mod devices;
pub(super) use devices::{single_device_memory, DeviceBinding};
#[path = "offload_moe.rs"]
mod moe;
#[path = "offload_preflight.rs"]
mod preflight;

/// Validate direct embedding/FFI requests before native backend initialization.
pub(super) fn validate_request(n_gpu_layers: u32, compiled: bool) -> Result<(), InferenceError> {
    if n_gpu_layers > i32::MAX as u32 {
        return Err(InferenceError::InputValidation(
            "GPU layer count must be in 0..=2147483647".into(),
        ));
    }
    if n_gpu_layers > 0 && !compiled {
        return Err(InferenceError::ModelError(
            "Native GGUF GPU inference not compiled for this platform; refusing CPU fallback"
                .into(),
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
    )?;
    config
        .flash_attn
        .validate(config.n_gpu_layers)
        .map_err(|reason| InferenceError::InputValidation(reason.into()))?;
    config
        .moe_experts
        .validate(config.n_gpu_layers, cfg!(feature = "gguf-cuda"))
        .map_err(|reason| InferenceError::InputValidation(reason.into()))
}

/// Serialize native GPU weight loading with every prepared-context allocation.
/// A GPU load is first projected (`offload_preflight.rs`) and refused before
/// any weight is allocated; the post-weight check remains the second line.
/// Neither is a hardware guarantee.
pub(super) fn load_weights(
    backend: &LlamaBackend,
    path: &Path,
    config: &GgufConfig,
) -> Result<(LlamaModel, ContextShape, usize, Option<DeviceBinding>), InferenceError> {
    let _allocation = (config.n_gpu_layers > 0)
        .then(lock_gpu_allocation)
        .transpose()?;
    let mut binding = (config.n_gpu_layers > 0)
        .then(DeviceBinding::capture)
        .transpose()?;
    let staging_bytes = match &binding {
        Some(binding) => timed("gpu_preflight", || {
            preflight::preflight_weights(backend, path, config, binding)
        })?,
        None => 0,
    };
    let params = devices::model_params(
        backend,
        config.n_gpu_layers,
        config.moe_experts,
        binding.as_ref(),
    )?;
    let model = timed("backend_load", || {
        LlamaModel::load_from_file(backend, path, &params)
    })
    .map_err(|e| InferenceError::ModelError(format!("load: {e}")))?;
    if let Some(binding) = &mut binding {
        binding.advice = moe::late_refusal_advice(&model, config.moe_experts);
    }
    let (shape, mut bytes) = timed("context_bound", || moe::context_for(&model, path, config));
    if shape.gpu_offload {
        // Every prepared/refill slot, and the runtime's memory ledger, carry
        // the same staging allowance.
        bytes = super::offload_projection::context_with_staging(bytes, staging_bytes)
            .ok_or_else(|| InferenceError::ModelError("GPU slot demand overflow".into()))?;
        check_context_memory(bytes, binding.as_ref())?;
    }
    Ok((model, shape, bytes, binding))
}

/// Keep the admission guard alive through native context allocation.
/// Initial pool slots and replacement/refill slots share this boundary.
pub(super) fn admit_context(
    shape: &ContextShape,
    bytes: usize,
    binding: Option<&DeviceBinding>,
) -> Result<Option<MutexGuard<'static, ()>>, InferenceError> {
    if !shape.gpu_offload {
        return Ok(None);
    }
    let guard = lock_gpu_allocation()?;
    check_context_memory(bytes, binding)?;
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
    binding: Option<&DeviceBinding>,
) -> Result<(), InferenceError> {
    if let Some(bytes) = pool_demand(shape.gpu_offload, slot_bytes, capacity)? {
        let _guard = lock_gpu_allocation()?;
        check_context_memory(bytes, binding)?;
    }
    Ok(())
}

/// The process-wide gate shared with the CUDA allocator (`engine::gpu_admission`).
/// Hold it across native model loading AND the post-load context check, or
/// across context preflight AND allocation.
pub(super) fn lock_gpu_allocation() -> Result<MutexGuard<'static, ()>, InferenceError> {
    gpu_admission::lock_gpu_allocation().map_err(InferenceError::ModelError)
}

/// Check GPU context demand before llama.cpp creates the KV/compute buffers.
///
/// Weight placement uses an explicit layer split. Context scratch and KV
/// placement are not independently attested, so retain the full context
/// allowance on every bound device, and refuse registry identity drift.
/// This is a pre-allocation safety gate, not a promise that external processes
/// cannot change free memory between sampling and allocation.
fn check_context_memory(
    required_bytes: usize,
    binding: Option<&DeviceBinding>,
) -> Result<(), InferenceError> {
    let binding =
        binding.ok_or_else(|| InferenceError::ModelError("missing GPU binding".into()))?;
    admit_with_advice(required_bytes, &binding.memory_snapshot()?, binding.advice)
}

/// The shared predicate (`engine::gpu_admission`): reserve max(256 MiB,
/// total / 10) per device and refuse missing or inconsistent readings.
fn admit_with_advice(
    required_bytes: usize,
    device_memory: &[(usize, usize)],
    advice: &str,
) -> Result<(), InferenceError> {
    gpu_admission::admit_gpu_working_set(required_bytes, device_memory)
        .map_err(|reason| InferenceError::ModelError(format!("{reason}{advice}")))
}

#[cfg(test)]
fn admit_gpu_working_set(
    required_bytes: usize,
    device_memory: &[(usize, usize)],
) -> Result<(), InferenceError> {
    admit_with_advice(required_bytes, device_memory, "")
}

#[cfg(test)]
#[path = "offload_tests.rs"]
mod tests;
