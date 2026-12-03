//! Operator speculative-decoding mode (`GG_CORE_SPECULATIVE`).
//!
//! Defined beside the GGUF engine (like [`super::FlashAttentionPolicy`]) so
//! the config loader parses it and the inference engine consumes it. The
//! mode is only operator configuration: a request never selects it.

/// Longest accepted draft model id, matching the adaptive tier id rule.
const MAX_DRAFT_ID: usize = 128;

/// Operator speculative-decoding mode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SpeculativeMode {
    /// No speculation (default).
    #[default]
    Off,
    /// Draft-model speculation with this registered model id.
    Draft(String),
    /// Same-model multi-token prediction. The spelling is reserved, but the
    /// config loader refuses it: serving it needs admitted MTP slot pairs
    /// (`llama_cpp_2::speculative::MtpSpeculative` owns a target and an MTP
    /// context by value) that this build does not prepare.
    Mtp,
}

impl SpeculativeMode {
    /// Strict parse: exactly `off`, `mtp`, or `draft:<model_id>` with a
    /// 1..=128 byte id of ASCII letters, digits, `.`, `_` or `-`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "mtp" => Some(Self::Mtp),
            _ => value
                .strip_prefix("draft:")
                .filter(|id| valid_draft_id(id))
                .map(|id| Self::Draft(id.to_string())),
        }
    }

    /// The draft model id, if this mode names one.
    pub fn draft_id(&self) -> Option<&str> {
        match self {
            Self::Draft(id) => Some(id),
            _ => None,
        }
    }
}

fn valid_draft_id(id: &str) -> bool {
    (1..=MAX_DRAFT_ID).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
