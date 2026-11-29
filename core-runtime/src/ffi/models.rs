// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Model management functions for FFI (lifecycle-aware v1 API)

use std::ffi::{c_char, CStr, CString};

use super::error::{set_last_error, CoreErrorCode};
use super::runtime::CoreRuntime;
use super::types::CoreModelMetadata;

/// Load a model via ModelLifecycle.
/// # Safety
/// `runtime`, `model_path`, and `out_handle_id` must be valid non-null pointers for
/// the duration of the call; `model_path` must be a valid NUL-terminated C string and
/// `out_handle_id` must be writable. The `CoreErrorCode` return indicates success or failure.
#[no_mangle]
pub unsafe extern "C" fn core_model_load(
    runtime: *mut CoreRuntime,
    model_path: *const c_char,
    out_handle_id: *mut u64,
) -> CoreErrorCode {
    if runtime.is_null() || model_path.is_null() || out_handle_id.is_null() {
        set_last_error("null pointer argument");
        return CoreErrorCode::NullPointer;
    }

    let rt = &*runtime;
    let path_str = match CStr::from_ptr(model_path).to_str() {
        Ok(s) => s,
        Err(_) => {
            set_last_error("invalid UTF-8 in model_path");
            return CoreErrorCode::InvalidParams;
        }
    };

    // One admitted sequence for embedded loads (plan v4 §6): the file-size
    // reservation, then weights plus `max_concurrent` prepared contexts are
    // reserved before any context exists, then registered. Single-context
    // threads per context (V7, V1_EMBEDDED_CONTRACT_BASELINE).
    let lifecycle = &rt.inner.model_lifecycle;
    let limits = lifecycle.resource_limits();
    let spec = crate::models::PoolSpec::embedded(limits);
    let loader = &rt.inner.model_loader;
    let result = crate::models::prepare_model_with_spec(loader, limits, path_str, None, spec).map(
        |prepared| {
            rt.tokio
                .block_on(crate::models::register_prepared(lifecycle, prepared))
        },
    );
    match result.and_then(|registered| registered) {
        Ok(loaded) => {
            *out_handle_id = loaded.handle_id;
            CoreErrorCode::Ok
        }
        Err(e) => load_error_code(e),
    }
}

/// FFI codes for the admitted load path, unchanged from the pre-pool ABI:
/// path/metadata errors keep their specific `LoadError` codes; backend and
/// lifecycle failures (including a pool that does not fit) are
/// `ModelLoadFailed`.
pub(super) fn load_error_code(error: crate::models::ModelOpError) -> CoreErrorCode {
    use crate::models::ModelOpError;
    match error {
        ModelOpError::Path(e) => e.into(),
        ModelOpError::Backend(e) => {
            set_last_error(format!("model load: {e}"));
            CoreErrorCode::ModelLoadFailed
        }
        ModelOpError::Lifecycle(e) => {
            set_last_error(format!("{e}"));
            CoreErrorCode::ModelLoadFailed
        }
    }
}

/// Unload a model via ModelLifecycle.
/// # Safety
/// `runtime` must be a valid non-null pointer from `core_runtime_create`, live for the
/// duration of the call. The `CoreErrorCode` return indicates success or failure.
#[no_mangle]
pub unsafe extern "C" fn core_model_unload(
    runtime: *mut CoreRuntime,
    handle_id: u64,
) -> CoreErrorCode {
    if runtime.is_null() {
        set_last_error("null pointer argument");
        return CoreErrorCode::NullPointer;
    }

    let rt = &*runtime;

    // Resolve handle -> model_id via lifecycle index
    let model_id = rt
        .tokio
        .block_on(async { rt.inner.model_lifecycle.get_model_id(handle_id).await });

    let model_id = match model_id {
        Some(id) => id,
        None => {
            set_last_error("model not found");
            return CoreErrorCode::ModelNotFound;
        }
    };

    let result = rt
        .tokio
        .block_on(async { rt.inner.model_lifecycle.unload(&model_id).await });

    match result {
        Ok(_) => CoreErrorCode::Ok,
        Err(e) => {
            set_last_error(format!("{}", e));
            CoreErrorCode::ModelNotFound
        }
    }
}

/// Get model info.
/// # Safety
/// `runtime` and `out_metadata` must be valid non-null pointers for the duration of the
/// call; `out_metadata` must be writable. On success it is populated with owned fields
/// the caller must free via `core_free_model_metadata`. The `CoreErrorCode` return
/// indicates success or failure.
#[no_mangle]
pub unsafe extern "C" fn core_model_info(
    runtime: *mut CoreRuntime,
    handle_id: u64,
    out_metadata: *mut CoreModelMetadata,
) -> CoreErrorCode {
    if runtime.is_null() || out_metadata.is_null() {
        set_last_error("null pointer argument");
        return CoreErrorCode::NullPointer;
    }

    let rt = &*runtime;
    let handle = crate::models::ModelHandle::new(handle_id);

    let metadata = rt
        .tokio
        .block_on(async { rt.inner.model_registry.get_metadata(handle).await });

    match metadata {
        Some(m) => {
            let name_cstr = CString::new(m.name).unwrap_or_default();
            (*out_metadata).name = name_cstr.into_raw();
            (*out_metadata).size_bytes = m.size_bytes;
            (*out_metadata).handle_id = handle_id;
            CoreErrorCode::Ok
        }
        None => {
            set_last_error("model not found");
            CoreErrorCode::ModelNotFound
        }
    }
}

/// Free model metadata.
/// # Safety
/// `metadata` must be null or a valid pointer previously populated by `core_model_info`
/// and not yet freed. After this call the owned fields are dangling and must not be reused.
#[no_mangle]
pub unsafe extern "C" fn core_free_model_metadata(metadata: *mut CoreModelMetadata) {
    if !metadata.is_null() {
        let m = &mut *metadata;
        if !m.name.is_null() {
            drop(CString::from_raw(m.name as *mut c_char));
            m.name = std::ptr::null();
        }
    }
}

/// List loaded models.
/// # Safety
/// `runtime`, `out_handles`, and `out_count` must be valid non-null pointers for the
/// duration of the call; `out_handles` must point to writable storage for at least
/// `max_count` `u64` values and `out_count` must be writable. The `CoreErrorCode`
/// return indicates success or failure.
#[no_mangle]
pub unsafe extern "C" fn core_model_list(
    runtime: *mut CoreRuntime,
    out_handles: *mut u64,
    max_count: u32,
    out_count: *mut u32,
) -> CoreErrorCode {
    if runtime.is_null() || out_handles.is_null() || out_count.is_null() {
        set_last_error("null pointer argument");
        return CoreErrorCode::NullPointer;
    }

    let rt = &*runtime;

    let models = rt
        .tokio
        .block_on(async { rt.inner.model_registry.list_models().await });

    let write_count = models.len().min(max_count as usize);
    for (i, info) in models.iter().take(write_count).enumerate() {
        *out_handles.add(i) = info.handle_id;
    }
    *out_count = write_count as u32;

    CoreErrorCode::Ok
}

/// Get count of loaded models.
/// # Safety
/// `runtime` and `out_count` must be valid non-null pointers for the duration of the
/// call; `out_count` must be writable. The `CoreErrorCode` return indicates success or failure.
#[no_mangle]
pub unsafe extern "C" fn core_model_count(
    runtime: *mut CoreRuntime,
    out_count: *mut u32,
) -> CoreErrorCode {
    if runtime.is_null() || out_count.is_null() {
        set_last_error("null pointer argument");
        return CoreErrorCode::NullPointer;
    }

    let rt = &*runtime;
    let count = rt
        .tokio
        .block_on(async { rt.inner.model_registry.count().await });
    *out_count = count as u32;

    CoreErrorCode::Ok
}

#[cfg(test)]
mod load_code_tests {
    use super::*;
    use crate::models::{LifecycleError, LoadError, ModelOpError};

    /// Plan v3 H: the admitted load path keeps the pre-pool ABI codes.
    #[test]
    fn admitted_load_errors_keep_their_abi_codes() {
        let code = |e| load_error_code(e);
        let path = |e| code(ModelOpError::Path(e));
        assert_eq!(
            path(LoadError::PathNotAllowed("x".into())),
            CoreErrorCode::InvalidParams
        );
        assert_eq!(
            path(LoadError::NotFound("x".into())),
            CoreErrorCode::ModelNotFound
        );
        assert_eq!(
            path(LoadError::InvalidFormat("x".into())),
            CoreErrorCode::ModelLoadFailed
        );
        assert_eq!(
            code(ModelOpError::Backend("x".into())),
            CoreErrorCode::ModelLoadFailed
        );
        let full = LifecycleError::ResourceExhausted("pool".into());
        assert_eq!(
            code(ModelOpError::Lifecycle(full)),
            CoreErrorCode::ModelLoadFailed
        );
    }
}
