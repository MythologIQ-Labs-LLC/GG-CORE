//! Generated tokens to text (#289).
//!
//! Control tokens stay hidden, except the reasoning delimiters `<think>`
//! and `</think>`. Qwen4 emits them as control tokens; hidden, its reasoning
//! and answer run together with no boundary a client could split on.

#[cfg(feature = "gguf")]
mod native {
    use llama_cpp_2::token::LlamaToken;
    use llama_cpp_2::vocab::LlamaVocab;

    /// Lossy UTF-8 of `tokens`, so multi-byte characters split across token
    /// boundaries decode correctly.
    pub fn text(vocab: &LlamaVocab<'_>, tokens: &[LlamaToken]) -> String {
        let mut bytes = Vec::new();
        for &token in tokens {
            bytes.extend_from_slice(&piece(vocab, token));
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn piece(vocab: &LlamaVocab<'_>, token: LlamaToken) -> Vec<u8> {
        let plain = vocab.token_to_piece(token, false, None);
        if !plain.is_empty() || !vocab.is_control(token) {
            return plain;
        }
        let special = vocab.token_to_piece(token, true, None);
        if super::is_reasoning_delimiter(&special) {
            special
        } else {
            plain
        }
    }
}

#[cfg(feature = "gguf")]
pub use native::text;

/// Whether a control token's text is a reasoning delimiter to keep visible.
#[cfg(any(test, feature = "gguf"))]
fn is_reasoning_delimiter(piece: &[u8]) -> bool {
    matches!(piece, b"<think>" | b"</think>")
}

#[cfg(test)]
mod tests {
    use super::is_reasoning_delimiter;

    #[test]
    fn only_the_reasoning_delimiters_are_revealed() {
        assert!(is_reasoning_delimiter(b"<think>"));
        assert!(is_reasoning_delimiter(b"</think>"));
        for hidden in [
            &b"<|im_end|>"[..],
            b"<|im_start|>",
            b"<think",
            b"",
            b" </think>",
        ] {
            assert!(!is_reasoning_delimiter(hidden));
        }
    }
}
