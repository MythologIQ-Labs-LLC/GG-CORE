// Copyright 2024-2026 GG-CORE Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded argument decoding for the typed inference FFI (#171).
//!
//! Every length bound is enforced BEFORE anything is allocated: a C string is
//! scanned for its NUL terminator over at most `max + 1` bytes (never an
//! unbounded `strlen`), and a batch count is checked before the pointer array
//! is read or the output vector is allocated.

use std::ffi::c_char;

use super::error::{set_last_error, CoreErrorCode};
use crate::engine::{MAX_BATCH_SIZE, MAX_TEXT_BYTES};

/// Maximum model identifier length accepted by the typed inference FFI (bytes,
/// excluding the NUL terminator).
pub const MAX_MODEL_ID_BYTES: usize = 1024;

/// Find the NUL terminator within the first `max + 1` bytes.
///
/// # Safety
/// `ptr` must be non-null and readable up to its NUL terminator or `max + 1`
/// bytes, whichever comes first.
unsafe fn bounded_bytes<'a>(ptr: *const c_char, max: usize) -> Option<&'a [u8]> {
    let bytes = ptr.cast::<u8>();
    for len in 0..=max {
        if *bytes.add(len) == 0 {
            return Some(std::slice::from_raw_parts(bytes, len));
        }
    }
    None
}

/// Decode a non-null, non-empty, bounded UTF-8 C string argument. Borrowed:
/// nothing is allocated. Failures set the thread-local error message.
///
/// # Safety
/// `ptr` must be null or satisfy the `bounded_bytes` contract.
pub(super) unsafe fn read_str<'a>(
    ptr: *const c_char,
    max: usize,
    what: &str,
) -> Result<&'a str, CoreErrorCode> {
    if ptr.is_null() {
        set_last_error(format!("null {what} pointer"));
        return Err(CoreErrorCode::NullPointer);
    }
    let Some(bytes) = bounded_bytes(ptr, max) else {
        set_last_error(format!("{what} exceeds maximum size of {max} bytes"));
        return Err(CoreErrorCode::InvalidParams);
    };
    if bytes.is_empty() {
        set_last_error(format!("{what} cannot be empty"));
        return Err(CoreErrorCode::InvalidParams);
    }
    std::str::from_utf8(bytes).map_err(|_| {
        set_last_error(format!("invalid UTF-8 in {what}"));
        CoreErrorCode::InvalidParams
    })
}

/// Decode one text input (at most `MAX_TEXT_BYTES`) into an owned string.
///
/// # Safety
/// As `read_str`.
pub(super) unsafe fn read_text(ptr: *const c_char) -> Result<String, CoreErrorCode> {
    read_str(ptr, MAX_TEXT_BYTES, "text").map(str::to_owned)
}

/// Decode a batch of `count` texts. The count is bounded to
/// `1..=MAX_BATCH_SIZE` before the array is read; each item is bounded as in
/// `read_text`.
///
/// # Safety
/// `texts` must be null or point to `count` readable `const char *` entries,
/// each null or satisfying the `read_str` contract.
pub(super) unsafe fn read_batch(
    texts: *const *const c_char,
    count: usize,
) -> Result<Vec<String>, CoreErrorCode> {
    if texts.is_null() {
        set_last_error("null texts pointer");
        return Err(CoreErrorCode::NullPointer);
    }
    if count == 0 || count > MAX_BATCH_SIZE {
        set_last_error(format!(
            "batch size must be in 1..={MAX_BATCH_SIZE}, got {count}"
        ));
        return Err(CoreErrorCode::InvalidParams);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let text = read_str(*texts.add(i), MAX_TEXT_BYTES, &format!("texts[{i}]"))?;
        out.push(text.to_owned());
    }
    Ok(out)
}

#[cfg(test)]
#[path = "typed_input_tests.rs"]
mod tests;
