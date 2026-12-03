// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed inference FFI (#171): embeddings and text classification.
//!
//! Same conventions as `core_infer`: null checks, session validation, UTF-8
//! validation, thread-local error messages and `CoreErrorCode` returns. In
//! addition, every length bound is enforced before allocation (see
//! `typed_input`) and every entry point converts a panic into `Internal`
//! instead of unwinding into C. Every request goes through
//! `Runtime::infer_typed` (validation, ingress scan, working-memory
//! admission, engine with capability check and deadline, egress sanitize):
//! the model is never called directly.

use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};

use super::auth::CoreSession;
use super::error::{set_last_error, CoreErrorCode};
use super::runtime::CoreRuntime;
use super::typed_input::{read_batch, read_str, read_text, MAX_MODEL_ID_BYTES};
use super::typed_result::{write_classification, write_embeddings};
use super::types::{CoreClassificationResult, CoreEmbeddingResult};
use crate::engine::{InferenceCapability, InferenceInput, InferenceOutput};

/// Run `body`, converting a panic into `Internal` (never unwinds into C).
fn guarded(body: impl FnOnce() -> CoreErrorCode) -> CoreErrorCode {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| {
        set_last_error("internal error: panic in typed inference");
        CoreErrorCode::Internal
    })
}

/// Reset `out` to its empty value so it is always safe to free, whatever the
/// outcome. Its previous contents are not read (they may be uninitialized).
///
/// # Safety
/// `out` must be null or valid for writes of `T`.
unsafe fn init_out<'a, T: Default>(out: *mut T) -> Option<&'a mut T> {
    if out.is_null() {
        set_last_error("null out_result pointer");
        return None;
    }
    out.write(T::default());
    Some(&mut *out)
}

/// Check handles, validate the session, decode `model_id` and the input,
/// then run one typed request through the secure façade.
///
/// # Safety
/// Pointer contracts as documented on the public entry points.
unsafe fn run_typed(
    runtime: *mut CoreRuntime,
    session: *mut CoreSession,
    model_id: *const c_char,
    input: impl FnOnce() -> Result<InferenceInput, CoreErrorCode>,
    capability: InferenceCapability,
    timeout_ms: u64,
) -> Result<InferenceOutput, CoreErrorCode> {
    if runtime.is_null() || session.is_null() {
        set_last_error("null runtime or session pointer");
        return Err(CoreErrorCode::NullPointer);
    }
    if model_id.is_null() {
        set_last_error("null model_id pointer");
        return Err(CoreErrorCode::NullPointer);
    }
    let rt = &*runtime;
    let sess = &*session;
    rt.tokio
        .block_on(async { rt.inner.ipc_handler.auth.validate(&sess.token).await })
        .map_err(CoreErrorCode::from)?;
    let model = read_str(model_id, MAX_MODEL_ID_BYTES, "model_id")?;
    let input = input()?;
    let timeout = (timeout_ms != 0).then_some(timeout_ms);
    rt.tokio
        .block_on(rt.inner.infer_typed(model, input, capability, timeout))
        .map_err(CoreErrorCode::from)
}

/// Embed one text through the secure typed inference path.
/// # Safety
/// `runtime` and `session` must be null or live handles from
/// `core_runtime_create` / `core_authenticate`. `model_id` and `text` must be
/// null or NUL-terminated C strings (at most `MAX_MODEL_ID_BYTES` and
/// `MAX_TEXT_BYTES` bytes are read before the terminator). `out_result` must
/// be null or writable; on every return except a null `out_result` it is
/// initialized (empty on failure) and must be released with
/// `core_free_embedding_result`. `timeout_ms` 0 means no deadline.
#[no_mangle]
pub unsafe extern "C" fn core_embed(
    runtime: *mut CoreRuntime,
    session: *mut CoreSession,
    model_id: *const c_char,
    text: *const c_char,
    timeout_ms: u64,
    out_result: *mut CoreEmbeddingResult,
) -> CoreErrorCode {
    guarded(|| {
        let Some(out) = init_out(out_result) else {
            return CoreErrorCode::NullPointer;
        };
        let input = || read_text(text).map(InferenceInput::Text);
        let capability = InferenceCapability::Embedding;
        match run_typed(runtime, session, model_id, input, capability, timeout_ms) {
            Ok(output) => write_embeddings(output, out),
            Err(code) => code,
        }
    })
}

/// Embed a batch of `text_count` texts (1..=`MAX_BATCH_SIZE`); one row per
/// input, in input order.
/// # Safety
/// As `core_embed`; `texts` must be null or point to `text_count` readable
/// entries, each null or a NUL-terminated C string. The count is checked
/// before the array is read.
#[no_mangle]
pub unsafe extern "C" fn core_embed_batch(
    runtime: *mut CoreRuntime,
    session: *mut CoreSession,
    model_id: *const c_char,
    texts: *const *const c_char,
    text_count: usize,
    timeout_ms: u64,
    out_result: *mut CoreEmbeddingResult,
) -> CoreErrorCode {
    guarded(|| {
        let Some(out) = init_out(out_result) else {
            return CoreErrorCode::NullPointer;
        };
        let input = || read_batch(texts, text_count).map(InferenceInput::TextBatch);
        let capability = InferenceCapability::Embedding;
        match run_typed(runtime, session, model_id, input, capability, timeout_ms) {
            Ok(output) => write_embeddings(output, out),
            Err(code) => code,
        }
    })
}

/// Classify one text through the secure typed inference path.
/// # Safety
/// As `core_embed`, with `out_result` released by
/// `core_free_classification_result`.
#[no_mangle]
pub unsafe extern "C" fn core_classify(
    runtime: *mut CoreRuntime,
    session: *mut CoreSession,
    model_id: *const c_char,
    text: *const c_char,
    timeout_ms: u64,
    out_result: *mut CoreClassificationResult,
) -> CoreErrorCode {
    guarded(|| {
        let Some(out) = init_out(out_result) else {
            return CoreErrorCode::NullPointer;
        };
        let input = || read_text(text).map(InferenceInput::Text);
        let capability = InferenceCapability::TextClassification;
        match run_typed(runtime, session, model_id, input, capability, timeout_ms) {
            Ok(output) => write_classification(output, out),
            Err(code) => code,
        }
    })
}
