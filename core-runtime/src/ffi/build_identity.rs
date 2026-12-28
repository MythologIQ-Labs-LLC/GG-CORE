// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Model-free producer identity query.

use std::ffi::{c_char, CString};
use std::ptr;

use super::error::{set_last_error, CoreErrorCode};

/// Get the loaded producer's build identity as JSON, without a runtime/session.
/// # Safety
/// `out_json` may be null (returns NullPointer), or must point to a writable,
/// aligned char-pointer slot with no live allocation requiring release. On any
/// return with a valid slot, it is null on failure or owns a NUL-terminated
/// UTF-8 string on success. Release it exactly once with the same library's
/// `core_free_string`.
#[no_mangle]
pub unsafe extern "C" fn core_get_build_identity_json(out_json: *mut *mut c_char) -> CoreErrorCode {
    // SAFETY: the caller supplies the output slot described above.
    unsafe { query_identity(out_json, crate::build_identity::version_json) }
}

unsafe fn query_identity(
    out_json: *mut *mut c_char,
    produce: impl FnOnce() -> Result<String, serde_json::Error>,
) -> CoreErrorCode {
    if out_json.is_null() {
        set_last_error("null build identity output pointer");
        return CoreErrorCode::NullPointer;
    }
    // Never publish a stale pointer or partial allocation on an error.
    unsafe { out_json.write(ptr::null_mut()) };
    match identity_c_string(produce()) {
        Ok(json) => {
            unsafe { out_json.write(json.into_raw()) };
            CoreErrorCode::Ok
        }
        Err(code) => code,
    }
}

fn identity_c_string(
    document: Result<String, serde_json::Error>,
) -> Result<CString, CoreErrorCode> {
    let json = document.map_err(|err| {
        set_last_error(format!("build identity serialization failed: {err}"));
        CoreErrorCode::Internal
    })?;
    CString::new(json).map_err(|_| {
        set_last_error("build identity contains an unexpected NUL");
        CoreErrorCode::Internal
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::{core_clear_last_error, core_free_string, core_get_last_error};
    use std::ffi::CStr;

    #[test]
    fn null_output_is_refused_with_thread_local_detail() {
        core_clear_last_error();
        assert_eq!(
            unsafe { core_get_build_identity_json(ptr::null_mut()) },
            CoreErrorCode::NullPointer
        );
        assert!(!core_get_last_error().is_null());
        assert_eq!(
            unsafe { CStr::from_ptr(core_get_last_error()) }
                .to_str()
                .unwrap(),
            "null build identity output pointer"
        );
        core_clear_last_error();
    }

    #[test]
    fn repeated_calls_own_independent_strings_and_preserve_last_error() {
        set_last_error("prior error");
        let mut first = std::ptr::NonNull::<c_char>::dangling().as_ptr();
        let mut second = ptr::null_mut();
        assert_eq!(
            unsafe { core_get_build_identity_json(&mut first) },
            CoreErrorCode::Ok
        );
        assert_eq!(
            unsafe { core_get_build_identity_json(&mut second) },
            CoreErrorCode::Ok
        );
        assert!(!first.is_null() && !second.is_null());
        assert_ne!(first, second);
        let expected = crate::build_identity::version_json().unwrap();
        assert_eq!(
            unsafe { CStr::from_ptr(first) }.to_bytes(),
            expected.as_bytes()
        );
        unsafe { core_free_string(first) };
        assert_eq!(
            unsafe { CStr::from_ptr(second) }.to_bytes(),
            expected.as_bytes()
        );
        unsafe { core_free_string(second) };
        assert_eq!(
            unsafe { CStr::from_ptr(core_get_last_error()) }
                .to_str()
                .unwrap(),
            "prior error"
        );
        core_clear_last_error();
    }

    #[test]
    fn conversion_errors_set_internal_and_do_not_produce_owned_strings() {
        let mut output = std::ptr::NonNull::<c_char>::dangling().as_ptr();
        let slot = &mut output as *mut *mut c_char;
        let code = unsafe {
            query_identity(slot, || {
                assert!(slot.read().is_null());
                serde_json::from_str::<String>("not JSON")
            })
        };
        assert_eq!(code, CoreErrorCode::Internal);
        assert!(output.is_null());
        assert!(!core_get_last_error().is_null());
        core_clear_last_error();

        output = std::ptr::NonNull::<c_char>::dangling().as_ptr();
        let slot = &mut output as *mut *mut c_char;
        let code = unsafe {
            query_identity(slot, || {
                assert!(slot.read().is_null());
                Ok("unexpected\0NUL".into())
            })
        };
        assert_eq!(code, CoreErrorCode::Internal);
        assert!(output.is_null());
        assert!(!core_get_last_error().is_null());
        core_clear_last_error();
    }

    #[test]
    fn concurrent_calls_are_model_free_and_error_state_is_thread_local() {
        set_last_error("parent");
        let expected = crate::build_identity::version_json().unwrap();
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let expected = expected.clone();
                std::thread::spawn(move || {
                    assert!(core_get_last_error().is_null());
                    let mut output = ptr::null_mut();
                    assert_eq!(
                        unsafe { core_get_build_identity_json(&mut output) },
                        CoreErrorCode::Ok
                    );
                    assert!(!output.is_null());
                    assert_eq!(
                        unsafe { CStr::from_ptr(output) }.to_bytes(),
                        expected.as_bytes()
                    );
                    unsafe { core_free_string(output) };
                    assert!(core_get_last_error().is_null());
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(
            unsafe { CStr::from_ptr(core_get_last_error()) }
                .to_str()
                .unwrap(),
            "parent"
        );
        core_clear_last_error();
    }
}
