//! FFI usage accessor: mapping and null-safety (no model required).

use super::*;
use std::ffi::CString;

fn result(prompt: Option<usize>, reason: Option<FinishReason>) -> InferenceResult {
    InferenceResult {
        output: "ok".into(),
        tokens_generated: 7,
        finished: true,
        prompt_tokens: prompt,
        finish_reason: reason,
    }
}

#[test]
fn usage_maps_counts_and_reasons() {
    let usage = usage_of(&result(Some(12), Some(FinishReason::MaxTokens)));
    assert_eq!(usage.prompt_tokens, 12);
    assert!(usage.prompt_tokens_known);
    assert_eq!(usage.completion_tokens, 7);
    assert_eq!(usage.finish_reason, CoreFinishReason::Length);
    let unknown = usage_of(&result(None, None));
    assert!(!unknown.prompt_tokens_known);
    assert_eq!(unknown.prompt_tokens, 0);
    assert_eq!(unknown.finish_reason, CoreFinishReason::Unknown);
    let stop = usage_of(&result(None, Some(FinishReason::Stop)));
    assert_eq!(stop.finish_reason, CoreFinishReason::Stop);
}

#[test]
fn failure_usage_has_no_counts() {
    let cancelled = usage_of_failure(CoreErrorCode::Cancelled);
    assert_eq!(cancelled.finish_reason, CoreFinishReason::Cancelled);
    assert_eq!(
        (cancelled.prompt_tokens, cancelled.completion_tokens),
        (0, 0)
    );
    let deadline = usage_of_failure(CoreErrorCode::Timeout);
    assert_eq!(deadline.finish_reason, CoreFinishReason::Deadline);
    let failed = usage_of_failure(CoreErrorCode::InferenceFailed);
    assert_eq!(failed.finish_reason, CoreFinishReason::Error);
}

#[test]
fn null_handles_are_refused_and_usage_is_initialized() {
    let model = CString::new("m").unwrap();
    let prompt = CString::new("p").unwrap();
    let mut out = CoreInferenceResult::default();
    let mut usage = CoreInferenceUsage {
        prompt_tokens: 99,
        completion_tokens: 99,
        finish_reason: CoreFinishReason::Stop,
        prompt_tokens_known: true,
    };
    // SAFETY: null handles are refused before any dereference.
    let code = unsafe {
        core_infer_with_usage(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            model.as_ptr(),
            prompt.as_ptr(),
            std::ptr::null(),
            &mut out,
            &mut usage,
        )
    };
    assert_eq!(code, CoreErrorCode::NullPointer);
    assert_eq!(usage, usage_of_failure(CoreErrorCode::NullPointer));
    assert!(out.output_text.is_null());
}

#[test]
fn null_out_pointers_never_crash() {
    // SAFETY: every pointer is null; the function must not dereference any.
    let code = unsafe {
        core_infer_with_usage(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(code, CoreErrorCode::NullPointer);
}
