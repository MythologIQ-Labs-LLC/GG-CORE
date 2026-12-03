//! Flash-attention policy for GGUF contexts.
//!
//! GPU flash attention is llama.cpp's own kernel (`GGML_OP_FLASH_ATTN_EXT`,
//! CUDA and Metal backends). GG-CORE only selects the policy llama.cpp
//! receives in `llama_context_params::flash_attn_type`; it ships no separate
//! attention kernel. `Auto` lets llama.cpp enable the kernel when the model
//! and backend support it. Native GPU evidence is still pending.

use std::fmt;

/// When llama.cpp may use its flash-attention kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlashAttentionPolicy {
    /// llama.cpp decides per model and backend (`LLAMA_FLASH_ATTN_TYPE_AUTO`).
    #[default]
    Auto,
    /// Always request the kernel; only valid with GPU offload.
    Enabled,
    /// Never use the kernel.
    Disabled,
}

impl FlashAttentionPolicy {
    /// The C `enum llama_flash_attn_type` value (llama.h: AUTO = -1,
    /// DISABLED = 0, ENABLED = 1; bindgen maps the enum to `c_int`).
    pub const fn as_llama(self) -> std::os::raw::c_int {
        match self {
            Self::Auto => -1,
            Self::Disabled => 0,
            Self::Enabled => 1,
        }
    }

    /// Strict parse of `GG_CORE_FLASH_ATTN`: exactly `auto`, `on` or `off`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "on" => Some(Self::Enabled),
            "off" => Some(Self::Disabled),
            _ => None,
        }
    }

    /// The environment spelling (`auto`, `on`, `off`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Enabled => "on",
            Self::Disabled => "off",
        }
    }

    /// `Enabled` requires GPU layer offload; CPU-only loads refuse it.
    pub fn validate(self, n_gpu_layers: u32) -> Result<(), &'static str> {
        if self == Self::Enabled && n_gpu_layers == 0 {
            return Err("flash attention `on` requires GPU layer offload (n_gpu_layers > 0)");
        }
        Ok(())
    }
}

impl fmt::Display for FlashAttentionPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::FlashAttentionPolicy as P;

    #[test]
    fn policy_maps_to_llama_h_values() {
        assert_eq!(P::Auto.as_llama(), -1);
        assert_eq!(P::Disabled.as_llama(), 0);
        assert_eq!(P::Enabled.as_llama(), 1);
        assert_eq!(P::default(), P::Auto);
    }

    #[test]
    fn parse_is_strict_and_round_trips() {
        for p in [P::Auto, P::Enabled, P::Disabled] {
            assert_eq!(P::parse(p.as_str()), Some(p));
            assert_eq!(p.to_string(), p.as_str());
        }
        for bad in ["", "AUTO", "On", "true", "1", "enabled", " on", "off "] {
            assert_eq!(P::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn enabled_requires_gpu_offload() {
        assert!(P::Enabled.validate(0).is_err());
        assert!(P::Enabled.validate(1).is_ok());
        assert!(P::Auto.validate(0).is_ok() && P::Disabled.validate(0).is_ok());
    }
}
