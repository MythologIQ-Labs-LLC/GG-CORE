//! `GG_CORE_FLASH_ATTN` parsing: strict values, GPU-offload requirement.

use std::ffi::OsStr;

use super::*;
use crate::test_env::env_guard;

#[test]
fn absent_flash_policy_is_auto() {
    assert_eq!(parse_flash_attn(None, 0), Ok(FlashAttentionPolicy::Auto));
    assert_eq!(
        GgufEnvConfig::default().flash_attn,
        FlashAttentionPolicy::Auto
    );
}

#[test]
fn flash_policy_accepts_exact_spellings_only() {
    let ok = |v: &str| parse_flash_attn(Some(OsStr::new(v)), 1);
    assert_eq!(ok("auto"), Ok(FlashAttentionPolicy::Auto));
    assert_eq!(ok("on"), Ok(FlashAttentionPolicy::Enabled));
    assert_eq!(ok("off"), Ok(FlashAttentionPolicy::Disabled));
    for bad in ["", "AUTO", "On", "true", "1", "yes", "enabled", " off"] {
        assert!(
            matches!(
                ok(bad),
                Err(ResourceConfigError::Invalid { var: FLASH_VAR, .. })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn flash_on_requires_gpu_layer_offload() {
    let on = Some(OsStr::new("on"));
    assert!(matches!(
        parse_flash_attn(on, 0),
        Err(ResourceConfigError::OutOfRange { var: FLASH_VAR, .. })
    ));
    assert_eq!(parse_flash_attn(on, 2), Ok(FlashAttentionPolicy::Enabled));
    let off = Some(OsStr::new("off"));
    assert_eq!(parse_flash_attn(off, 0), Ok(FlashAttentionPolicy::Disabled));
}

#[test]
fn loader_reads_and_refuses_the_process_variable() {
    let _lock = env_guard();
    std::env::remove_var("GG_CORE_N_GPU_LAYERS");
    std::env::set_var(FLASH_VAR, "off");
    assert_eq!(
        load_gguf_config().unwrap().flash_attn,
        FlashAttentionPolicy::Disabled
    );
    std::env::set_var(FLASH_VAR, "fast");
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    std::env::set_var(FLASH_VAR, "on");
    assert!(matches!(load_gguf_config(), Err(ConfigError::Resource(_))));
    std::env::remove_var(FLASH_VAR);
    assert_eq!(
        load_gguf_config().unwrap().flash_attn,
        FlashAttentionPolicy::Auto
    );
}
