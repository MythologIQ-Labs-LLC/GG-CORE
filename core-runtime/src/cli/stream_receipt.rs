//! Opt-in terminal metadata for `infer --stream` (#289). Split from
//! `ipc_client.rs` (Section 4 Razor).
//!
//! When `GG_CORE_STREAM_RECEIPT` holds a 32-hex-digit tag chosen by the
//! caller, the final (or error) chunk's finish reason and token counts go to
//! stderr as `gg-core-stream:<tag>:<json>`, apart from generated stdout. The
//! tag lets a wrapper tell its own receipt from model text it cannot trust.

use crate::ipc::protocol::StreamChunk;

const VAR: &str = "GG_CORE_STREAM_RECEIPT";

fn valid_tag(tag: &str) -> bool {
    tag.len() == 32 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn emit(chunk: &StreamChunk) {
    let Ok(tag) = std::env::var(VAR) else {
        return;
    };
    if !valid_tag(&tag) {
        return;
    }
    let receipt = serde_json::json!({
        "finish_reason": chunk.finish_reason,
        "prompt_tokens": chunk.prompt_tokens,
        "completion_tokens": chunk.completion_tokens,
    });
    eprintln!("gg-core-stream:{tag}:{receipt}");
}

#[cfg(test)]
#[test]
fn only_a_32_hex_digit_tag_enables_the_receipt() {
    assert!(valid_tag("0123456789abcdefABCDEF0123456789"));
    for tag in [
        "",
        "0123",
        "0123456789abcdef0123456789abcdeg",
        "0123456789abcdef0123456789abcdef0",
    ] {
        assert!(!valid_tag(tag), "{tag}");
    }
}
