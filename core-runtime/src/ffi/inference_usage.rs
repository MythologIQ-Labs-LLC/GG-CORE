// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Usage accounting for the text inference FFI (additive ABI).
//!
//! `CoreInferenceResult` is caller-allocated, so it is never extended.
//! Usage travels in a separate caller-allocated `CoreInferenceUsage`
//! filled by `core_infer_with_usage`; `core_infer` is unchanged.

use std::ffi::c_char;

use super::auth::CoreSession;
use super::error::{set_last_error, CoreErrorCode};
use super::inference::infer_checked;
use super::inference_result::write_inference_result;
use super::runtime::CoreRuntime;
use super::types::{CoreInferenceParams, CoreInferenceResult};
use crate::engine::{FinishReason, InferenceResult};

/// Why generation stopped (`Unknown` when the backend did not report it).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreFinishReason {
    Unknown = 0,
    Stop = 1,
    Length = 2,
    Cancelled = 3,
    Deadline = 4,
    Error = 5,
}

/// Token usage of one text inference.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreInferenceUsage {
    /// Tokenized prompt length; meaningful only when `prompt_tokens_known`.
    pub prompt_tokens: u32,
    /// Generated (completion) tokens; equals `tokens_generated`.
    pub completion_tokens: u32,
    /// Why generation stopped.
    pub finish_reason: CoreFinishReason,
    /// Whether the backend measured `prompt_tokens`.
    pub prompt_tokens_known: bool,
}

impl Default for CoreInferenceUsage {
    fn default() -> Self {
        Self {
            prompt_tokens: 0,
            completion_tokens: 0,
            finish_reason: CoreFinishReason::Unknown,
            prompt_tokens_known: false,
        }
    }
}

fn finish_reason(reason: Option<&FinishReason>) -> CoreFinishReason {
    match reason {
        None => CoreFinishReason::Unknown,
        Some(FinishReason::Stop | FinishReason::ContentFiltered) => CoreFinishReason::Stop,
        Some(FinishReason::MaxTokens) => CoreFinishReason::Length,
        Some(FinishReason::Timeout) => CoreFinishReason::Deadline,
        Some(FinishReason::Cancelled) => CoreFinishReason::Cancelled,
    }
}

/// Usage of a successful result (counts saturate at `u32::MAX`).
pub(super) fn usage_of(result: &InferenceResult) -> CoreInferenceUsage {
    let saturate = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    CoreInferenceUsage {
        prompt_tokens: result.prompt_tokens.map_or(0, saturate),
        completion_tokens: saturate(result.tokens_generated),
        finish_reason: finish_reason(result.finish_reason.as_ref()),
        prompt_tokens_known: result.prompt_tokens.is_some(),
    }
}

/// Usage of a failed call: no counts, a reason derived from the code.
pub(super) fn usage_of_failure(code: CoreErrorCode) -> CoreInferenceUsage {
    let finish_reason = match code {
        CoreErrorCode::Cancelled => CoreFinishReason::Cancelled,
        CoreErrorCode::Timeout => CoreFinishReason::Deadline,
        _ => CoreFinishReason::Error,
    };
    CoreInferenceUsage {
        finish_reason,
        ..CoreInferenceUsage::default()
    }
}

/// `core_infer` that also reports token usage.
/// # Safety
/// As `core_infer`. `out_usage` must be null or writable; when non-null it
/// is always initialized (zero counts, `Error`/`Cancelled`/`Deadline` on
/// failure). A null `out_usage` behaves exactly like `core_infer`.
/// `out_result` is released with `core_free_result` as usual.
#[no_mangle]
pub unsafe extern "C" fn core_infer_with_usage(
    runtime: *mut CoreRuntime,
    session: *mut CoreSession,
    model_id: *const c_char,
    prompt: *const c_char,
    params: *const CoreInferenceParams,
    out_result: *mut CoreInferenceResult,
    out_usage: *mut CoreInferenceUsage,
) -> CoreErrorCode {
    if !out_usage.is_null() {
        out_usage.write(CoreInferenceUsage::default());
    }
    // The null check and the only dereference of `out_result` are one step.
    let Some(out) = out_result.as_mut() else {
        set_last_error("null argument pointer");
        if !out_usage.is_null() {
            out_usage.write(usage_of_failure(CoreErrorCode::NullPointer));
        }
        return CoreErrorCode::NullPointer;
    };
    let (code, usage) = match infer_checked(runtime, session, model_id, prompt, params) {
        Ok(result) => {
            write_inference_result(&result, out);
            (CoreErrorCode::Ok, usage_of(&result))
        }
        Err(code) => (code, usage_of_failure(code)),
    };
    if !out_usage.is_null() {
        out_usage.write(usage);
    }
    code
}

#[cfg(test)]
#[path = "inference_usage_tests.rs"]
mod tests;
