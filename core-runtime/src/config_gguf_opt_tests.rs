//! Strict parsing of `GG_CORE_KV_TYPE`, `GG_CORE_PREFIX_CACHE` and
//! `GG_CORE_SPECULATIVE`: exact spellings, defaults off, fail-closed loads.

use std::ffi::OsStr;

use super::*;
use crate::config::gguf::load_gguf_config;
use crate::config::ConfigError;
use crate::test_env::env_guard;

fn os(v: &str) -> Option<&OsStr> {
    Some(OsStr::new(v))
}

#[test]
fn kv_type_defaults_to_f16_and_accepts_exact_spellings() {
    let auto = FlashAttentionPolicy::Auto;
    assert_eq!(parse_kv_type(None, auto), Ok(KvCacheKind::F16));
    assert_eq!(parse_kv_type(os("f16"), auto), Ok(KvCacheKind::F16));
    assert_eq!(parse_kv_type(os("q8_0"), auto), Ok(KvCacheKind::Q8_0));
    for bad in ["", "F16", "q8", "Q8_0", "q4_0", "f32", " q8_0", "on"] {
        assert!(
            matches!(
                parse_kv_type(os(bad), auto),
                Err(ResourceConfigError::Invalid {
                    var: KV_TYPE_VAR,
                    ..
                })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn q8_0_is_refused_when_flash_attention_is_off() {
    assert!(matches!(
        parse_kv_type(os("q8_0"), FlashAttentionPolicy::Disabled),
        Err(ResourceConfigError::OutOfRange {
            var: KV_TYPE_VAR,
            ..
        })
    ));
    assert_eq!(
        parse_kv_type(os("q8_0"), FlashAttentionPolicy::Enabled),
        Ok(KvCacheKind::Q8_0)
    );
    assert_eq!(
        parse_kv_type(os("f16"), FlashAttentionPolicy::Disabled),
        Ok(KvCacheKind::F16)
    );
}

#[test]
fn prefix_cache_is_off_unless_exactly_on() {
    assert_eq!(parse_prefix_cache(None), Ok(false));
    assert_eq!(parse_prefix_cache(os("off")), Ok(false));
    assert_eq!(parse_prefix_cache(os("on")), Ok(true));
    for bad in ["", "ON", "true", "1", "yes", "enabled", " on", "on "] {
        assert!(
            matches!(
                parse_prefix_cache(os(bad)),
                Err(ResourceConfigError::Invalid {
                    var: PREFIX_VAR,
                    ..
                })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn speculative_parses_off_mtp_and_draft_ids() {
    assert_eq!(parse_speculative(None), Ok(SpeculativeMode::Off));
    assert_eq!(parse_speculative(os("off")), Ok(SpeculativeMode::Off));
    assert_eq!(parse_speculative(os("mtp")), Ok(SpeculativeMode::Mtp));
    assert_eq!(
        parse_speculative(os("draft:qwen-0.5b_q4.K")),
        Ok(SpeculativeMode::Draft("qwen-0.5b_q4.K".into()))
    );
    let long = format!("draft:{}", "a".repeat(128));
    assert!(parse_speculative(os(&long)).is_ok());
    assert_eq!(SpeculativeMode::Draft("d".into()).draft_id(), Some("d"));
    assert_eq!(SpeculativeMode::Off.draft_id(), None);
}

#[test]
fn speculative_refuses_every_other_spelling() {
    let too_long = format!("draft:{}", "a".repeat(129));
    let bad_values = [
        "",
        "OFF",
        "on",
        "MTP",
        "draft",
        "draft:",
        "Draft:x",
        "draft: x",
        "draft:../m",
        "draft:a/b",
        "draft:a b",
        "draft:*",
        too_long.as_str(),
    ];
    for bad in bad_values {
        assert!(
            matches!(
                parse_speculative(os(bad)),
                Err(ResourceConfigError::Invalid { var: SPEC_VAR, .. })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn mtp_is_refused_by_validation_and_draft_passes() {
    assert!(matches!(
        validate_speculative(&SpeculativeMode::Mtp),
        Err(ResourceConfigError::OutOfRange { var: SPEC_VAR, .. })
    ));
    assert!(validate_speculative(&SpeculativeMode::Off).is_ok());
    assert!(validate_speculative(&SpeculativeMode::Draft("d".into())).is_ok());
}

#[test]
fn loader_reads_the_optimization_variables_strictly() {
    let _lock = env_guard();
    for var in [
        "GG_CORE_N_GPU_LAYERS",
        "GG_CORE_FLASH_ATTN",
        KV_TYPE_VAR,
        PREFIX_VAR,
        SPEC_VAR,
    ] {
        std::env::remove_var(var);
    }
    let defaults = load_gguf_config().unwrap();
    assert_eq!(defaults.kv_type, KvCacheKind::F16);
    assert!(!defaults.prefix_cache);
    assert_eq!(defaults.speculative, SpeculativeMode::Off);

    std::env::set_var(KV_TYPE_VAR, "q8_0");
    std::env::set_var(PREFIX_VAR, "on");
    std::env::set_var(SPEC_VAR, "draft:small");
    let set = load_gguf_config().unwrap();
    assert_eq!(set.kv_type, KvCacheKind::Q8_0);
    assert!(set.prefix_cache);
    assert_eq!(set.speculative, SpeculativeMode::Draft("small".into()));

    std::env::set_var("GG_CORE_FLASH_ATTN", "off");
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    std::env::remove_var("GG_CORE_FLASH_ATTN");
    std::env::set_var(SPEC_VAR, "mtp");
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    std::env::set_var(SPEC_VAR, "draft:");
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    std::env::set_var(PREFIX_VAR, "yes");
    std::env::remove_var(SPEC_VAR);
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    for var in [KV_TYPE_VAR, PREFIX_VAR, SPEC_VAR] {
        std::env::remove_var(var);
    }
}
