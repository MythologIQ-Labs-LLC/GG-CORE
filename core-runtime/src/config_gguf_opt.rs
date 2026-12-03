//! Inference-optimization GGUF settings (`GG_CORE_KV_TYPE`,
//! `GG_CORE_PREFIX_CACHE`, `GG_CORE_SPECULATIVE`), split from
//! `config_gguf.rs` (Section 4 Razor).
//!
//! Strict like every resource setting (#194): absent selects the default,
//! an invalid explicit value fails the load and never substitutes one.
//! Every optimization is off by default.

use std::ffi::OsStr;

use super::resource::ResourceConfigError;
use crate::engine::gguf::{FlashAttentionPolicy, KvCacheKind, SpeculativeMode};

pub(crate) const KV_TYPE_VAR: &str = "GG_CORE_KV_TYPE";
pub(crate) const PREFIX_VAR: &str = "GG_CORE_PREFIX_CACHE";
pub(crate) const SPEC_VAR: &str = "GG_CORE_SPECULATIVE";

/// Absent is `f16`; present must be `f16` or `q8_0` exactly. `q8_0` is
/// refused with flash attention `off`: llama.cpp cannot create a quantized
/// V cache without it.
pub(crate) fn parse_kv_type(
    raw: Option<&OsStr>,
    flash_attn: FlashAttentionPolicy,
) -> Result<KvCacheKind, ResourceConfigError> {
    let Some(raw) = raw else {
        return Ok(KvCacheKind::F16);
    };
    let kind = raw
        .to_str()
        .and_then(KvCacheKind::parse)
        .ok_or(ResourceConfigError::Invalid {
            var: KV_TYPE_VAR,
            expected: "f16 or q8_0",
        })?;
    if kind.requires_flash_attention() && flash_attn == FlashAttentionPolicy::Disabled {
        return Err(ResourceConfigError::OutOfRange {
            var: KV_TYPE_VAR,
            expected: "f16 unless GG_CORE_FLASH_ATTN is auto or on",
        });
    }
    Ok(kind)
}

/// Absent is off; present must be `off` or `on` exactly.
pub(crate) fn parse_prefix_cache(raw: Option<&OsStr>) -> Result<bool, ResourceConfigError> {
    match raw.map(OsStr::to_str) {
        None => Ok(false),
        Some(Some("off")) => Ok(false),
        Some(Some("on")) => Ok(true),
        Some(_) => Err(ResourceConfigError::Invalid {
            var: PREFIX_VAR,
            expected: "off or on",
        }),
    }
}

/// Absent is off; present must be exactly `off`, `mtp` or `draft:<model_id>`
/// ([`SpeculativeMode::parse`]).
pub(crate) fn parse_speculative(
    raw: Option<&OsStr>,
) -> Result<SpeculativeMode, ResourceConfigError> {
    let Some(raw) = raw else {
        return Ok(SpeculativeMode::Off);
    };
    raw.to_str()
        .and_then(SpeculativeMode::parse)
        .ok_or(ResourceConfigError::Invalid {
            var: SPEC_VAR,
            expected: "off, mtp or draft:<model_id> ([A-Za-z0-9._-], 1..=128 bytes)",
        })
}

/// Refuse modes this build cannot serve (fail closed at load, never at
/// request time): `mtp` needs MTP slot pairs that are not prepared.
pub(crate) fn validate_speculative(mode: &SpeculativeMode) -> Result<(), ResourceConfigError> {
    if *mode == SpeculativeMode::Mtp {
        return Err(ResourceConfigError::OutOfRange {
            var: SPEC_VAR,
            expected: "off or draft:<model_id> (mtp is not served by this build)",
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "config_gguf_opt_tests.rs"]
mod tests;
