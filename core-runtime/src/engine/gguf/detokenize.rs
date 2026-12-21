//! Generated tokens to text (#289).
//!
//! Control tokens stay hidden, except the reasoning delimiters `<think>`
//! and `</think>`. Qwen4 emits them as control tokens; hidden, its reasoning
//! and answer run together with no boundary a client could split on.
//!
//! Muse Glimmer 1.5 (#335) also keeps `<|eom|>` visible: it closes a
//! `to=self` or `to=commentary` message, and Meta's response template ends
//! reasoning only at `<|eom|>`. Hidden, reasoning runs into the `to=user`
//! answer. Scoped by architecture: other models still hide `<|eom|>`.

/// Which extra control tokens an architecture needs visible.
#[cfg(any(test, feature = "gguf"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reveal {
    Default,
    Glimmer,
}

#[cfg(any(test, feature = "gguf"))]
impl Reveal {
    pub fn for_arch(arch: &str) -> Self {
        if arch == "muse-glimmer" {
            Self::Glimmer
        } else {
            Self::Default
        }
    }
}

#[cfg(feature = "gguf")]
mod native {
    use llama_cpp_2::token::LlamaToken;
    use llama_cpp_2::vocab::LlamaVocab;

    use super::Reveal;

    /// Lossy UTF-8 of `tokens`, so multi-byte characters split across token
    /// boundaries decode correctly.
    pub fn text(vocab: &LlamaVocab<'_>, tokens: &[LlamaToken], reveal: Reveal) -> String {
        let mut bytes = Vec::new();
        for &token in tokens {
            bytes.extend_from_slice(&piece(vocab, token, reveal));
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn piece(vocab: &LlamaVocab<'_>, token: LlamaToken, reveal: Reveal) -> Vec<u8> {
        let plain = vocab.token_to_piece(token, false, None);
        if !plain.is_empty() || !vocab.is_control(token) {
            return plain;
        }
        let special = vocab.token_to_piece(token, true, None);
        if super::is_revealed(&special, reveal) {
            special
        } else {
            plain
        }
    }
}

#[cfg(feature = "gguf")]
pub use native::text;

/// Whether a control token's text stays visible under `reveal`.
#[cfg(any(test, feature = "gguf"))]
fn is_revealed(piece: &[u8], reveal: Reveal) -> bool {
    is_reasoning_delimiter(piece) || (reveal == Reveal::Glimmer && piece == b"<|eom|>")
}

/// Whether a control token's text is a reasoning delimiter to keep visible.
#[cfg(any(test, feature = "gguf"))]
fn is_reasoning_delimiter(piece: &[u8]) -> bool {
    matches!(piece, b"<think>" | b"</think>")
}

#[cfg(test)]
mod tests {
    use super::{is_reasoning_delimiter, is_revealed, Reveal};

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

    #[test]
    fn eom_is_revealed_only_for_glimmer() {
        assert_eq!(Reveal::for_arch("muse-glimmer"), Reveal::Glimmer);
        for arch in ["llama4", "llama", "qwen3", "", "muse-glimmer2"] {
            assert_eq!(Reveal::for_arch(arch), Reveal::Default);
        }
        assert!(is_revealed(b"<|eom|>", Reveal::Glimmer));
        assert!(!is_revealed(b"<|eom|>", Reveal::Default));
        for hidden in [&b"<|eot|>"[..], b"<|end_of_text|>", b"<|begin_of_text|>"] {
            assert!(!is_revealed(hidden, Reveal::Glimmer));
        }
        assert!(is_revealed(b"<think>", Reveal::Default));
        assert!(is_revealed(b"</think>", Reveal::Glimmer));
    }
}
