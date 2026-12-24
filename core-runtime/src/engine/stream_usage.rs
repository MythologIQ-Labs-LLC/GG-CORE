//! Usage facts carried by a clean stream completion
//! ([`super::StreamTerminal::Complete`]).
//!
//! The GGUF streaming generator measures them; every other producer of a
//! clean terminal reports [`StreamUsage::default`] (nothing known). A value
//! is only ever a backend-reported fact, never an estimate.

use super::FinishReason;

/// What a cleanly completed stream consumed and generated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamUsage {
    /// Tokenized prompt length, when the backend measured it.
    pub prompt_tokens: Option<u32>,
    /// Generated tokens, the end-of-generation token excluded (the unary
    /// `tokens_generated` rule).
    pub completion_tokens: Option<u32>,
    /// `Stop` (end-of-generation token) or `MaxTokens` (the token budget or
    /// the context window).
    pub finish_reason: Option<FinishReason>,
}

impl StreamUsage {
    /// Usage of a stream that emitted `emitted` tokens after a
    /// `prompt`-token prompt. When `end_of_generation`, the last emitted
    /// token was the end-of-generation token: it is not counted and the
    /// reason is `Stop`; otherwise the token or context limit ended it.
    pub fn measured(prompt: usize, emitted: usize, end_of_generation: bool) -> Self {
        let finish_reason = if end_of_generation {
            FinishReason::Stop
        } else {
            FinishReason::MaxTokens
        };
        let generated = emitted.saturating_sub(usize::from(end_of_generation));
        Self {
            prompt_tokens: u32::try_from(prompt).ok(),
            completion_tokens: Some(u32::try_from(generated).unwrap_or(u32::MAX)),
            finish_reason: Some(finish_reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_reports_nothing() {
        let usage = StreamUsage::default();
        assert_eq!(usage.prompt_tokens, None);
        assert_eq!(usage.completion_tokens, None);
        assert_eq!(usage.finish_reason, None);
    }

    #[test]
    fn measured_maps_end_of_generation_to_stop_else_max_tokens() {
        let stop = StreamUsage::measured(12, 4, true);
        assert_eq!(stop.prompt_tokens, Some(12));
        assert_eq!(stop.completion_tokens, Some(3), "end token not counted");
        assert_eq!(stop.finish_reason, Some(FinishReason::Stop));
        let length = StreamUsage::measured(12, 8, false);
        assert_eq!(length.finish_reason, Some(FinishReason::MaxTokens));
        assert_eq!(length.completion_tokens, Some(8));
    }

    #[test]
    fn unrepresentable_prompt_length_is_unknown_not_truncated() {
        let usage = StreamUsage::measured(usize::MAX, 2, true);
        if usize::BITS > 32 {
            assert_eq!(usage.prompt_tokens, None);
        }
        assert_eq!(usage.completion_tokens, Some(1));
        let empty = StreamUsage::measured(3, 0, false);
        assert_eq!(empty.completion_tokens, Some(0));
    }
}
