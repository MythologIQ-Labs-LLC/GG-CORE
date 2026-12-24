//! Fuzz target for output sanitization.
//!
//! Tests that arbitrary strings cannot cause panics in the output
//! sanitizer, and that sanitization produces valid UTF-8 output.

#![no_main]

use libfuzzer_sys::fuzz_target;
use gg_core::security::OutputSanitizer;

fuzz_target!(|data: &str| {
    let sanitizer = OutputSanitizer::default_sanitizer();

    // sanitize() should never panic on any input
    let result = sanitizer.sanitize(data);

    // Output should be valid UTF-8 (guaranteed by String type)
    // Check that length is reasonable
    assert!(
        result.output.len() <= data.len() * 2 + 100,
        "sanitized output unexpectedly large"
    );

    // An unmodified result must return the input unchanged.
    if !result.modified {
        assert_eq!(result.output, data, "unmodified output differs from input");
    }

    // validate_format() should never panic
    let _ = sanitizer.validate_format(data);
    let _ = sanitizer.validate_format(&result.output);
});
