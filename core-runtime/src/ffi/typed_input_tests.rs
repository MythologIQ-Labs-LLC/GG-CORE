//! Bounded typed-FFI argument decoding, split from `typed_input.rs` (Razor).
use super::*;
use std::ffi::CString;

fn text_of(len: usize) -> CString {
    CString::new(vec![b'a'; len]).expect("no interior NUL")
}

#[test]
fn text_at_the_bound_is_accepted_and_one_over_is_refused() {
    let at = text_of(MAX_TEXT_BYTES);
    let over = text_of(MAX_TEXT_BYTES + 1);
    // SAFETY: both are live NUL-terminated strings.
    unsafe {
        assert_eq!(read_text(at.as_ptr()).map(|s| s.len()), Ok(MAX_TEXT_BYTES));
        assert_eq!(read_text(over.as_ptr()), Err(CoreErrorCode::InvalidParams));
    }
}

#[test]
fn null_empty_and_invalid_utf8_are_refused() {
    let empty = CString::new("").unwrap();
    let invalid = CString::new(vec![0xff, 0xfe]).unwrap();
    // SAFETY: null is explicitly handled; the others are live C strings.
    unsafe {
        assert_eq!(read_text(std::ptr::null()), Err(CoreErrorCode::NullPointer));
        assert_eq!(read_text(empty.as_ptr()), Err(CoreErrorCode::InvalidParams));
        assert_eq!(
            read_text(invalid.as_ptr()),
            Err(CoreErrorCode::InvalidParams)
        );
    }
}

#[test]
fn model_id_is_bounded() {
    let over = text_of(MAX_MODEL_ID_BYTES + 1);
    // SAFETY: live NUL-terminated string.
    let result = unsafe { read_str(over.as_ptr(), MAX_MODEL_ID_BYTES, "model_id") };
    assert_eq!(result, Err(CoreErrorCode::InvalidParams));
}

#[test]
fn batch_count_is_bounded_before_the_array_is_read() {
    // A non-null pointer that must never be dereferenced: the count check
    // happens first, so an invalid array is never touched.
    let never_read = std::ptr::NonNull::<*const c_char>::dangling().as_ptr();
    // SAFETY: read_batch refuses both counts before reading `never_read`.
    unsafe {
        assert_eq!(read_batch(never_read, 0), Err(CoreErrorCode::InvalidParams));
        assert_eq!(
            read_batch(never_read, MAX_BATCH_SIZE + 1),
            Err(CoreErrorCode::InvalidParams)
        );
        assert_eq!(
            read_batch(std::ptr::null(), 1),
            Err(CoreErrorCode::NullPointer)
        );
    }
}

#[test]
fn batch_items_are_decoded_in_order_and_null_items_refused() {
    let a = CString::new("first").unwrap();
    let b = CString::new("second").unwrap();
    let ok = [a.as_ptr(), b.as_ptr()];
    let with_null = [a.as_ptr(), std::ptr::null()];
    // SAFETY: arrays hold `len` entries, each null or a live C string.
    unsafe {
        assert_eq!(
            read_batch(ok.as_ptr(), ok.len()),
            Ok(vec!["first".to_string(), "second".to_string()])
        );
        assert_eq!(
            read_batch(with_null.as_ptr(), with_null.len()),
            Err(CoreErrorCode::NullPointer)
        );
    }
}
