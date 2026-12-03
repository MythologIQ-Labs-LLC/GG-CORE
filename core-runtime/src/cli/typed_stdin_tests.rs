//! #171 bounded `--stdin` input for typed inference.

use super::*;
use crate::engine::MAX_TEXT_BYTES;

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn stdin_flag_parses_and_excludes_text() {
    let parsed = parse_typed_args(&args(&["--model", "m", "--stdin"])).unwrap();
    assert!(parsed.stdin && parsed.texts.is_empty());
    assert!(parse_typed_args(&args(&["--model", "m", "--stdin", "--text", "a"])).is_err());
    assert!(parse_typed_args(&args(&["--model", "m", "--stdin", "--stdin"])).is_err());
    assert!(parse_typed_args(&args(&["--model", "m"])).is_err());
}

#[test]
fn stdin_text_is_preserved_exactly() {
    let doc = "line one\n  line two\r\n\ttab\n";
    assert_eq!(read_stdin_text(doc.as_bytes()).unwrap(), doc);
}

#[test]
fn stdin_bound_empty_and_utf8_are_enforced() {
    let at_limit = vec![b'a'; MAX_TEXT_BYTES];
    assert_eq!(
        read_stdin_text(&at_limit[..]).unwrap().len(),
        MAX_TEXT_BYTES
    );
    let over = vec![b'a'; MAX_TEXT_BYTES + 1];
    assert!(read_stdin_text(&over[..]).unwrap_err().contains("exceeds"));
    assert!(read_stdin_text(&b""[..]).unwrap_err().contains("empty"));
    assert!(read_stdin_text(&[0xff, 0xfe][..])
        .unwrap_err()
        .contains("UTF-8"));
}

#[test]
fn oversize_error_never_echoes_input() {
    let mut over = b"SECRET-".to_vec();
    over.resize(MAX_TEXT_BYTES + 10, b'x');
    assert!(!read_stdin_text(&over[..]).unwrap_err().contains("SECRET"));
}
