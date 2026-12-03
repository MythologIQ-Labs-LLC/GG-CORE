//! `GG_CORE_KV_TYPE` mapping and the q8_0 working-memory estimate.

use super::KvCacheKind;
use crate::engine::gguf::working_memory::{working_memory_estimate, ContextShape, ModelDims};

/// Qwen2.5-0.5B shape (head length 64, 2 KV heads, 24 layers).
fn qwen() -> ModelDims {
    ModelDims {
        n_layer: 24,
        n_embd: 896,
        n_head: 14,
        n_head_kv: 2,
        n_vocab: 151_936,
        n_ff: Some(4864),
        head_k: None,
        head_v: None,
        unsupported: false,
    }
}

fn shape(kv_type: KvCacheKind) -> ContextShape {
    ContextShape {
        kv_type,
        ..ContextShape::new(4096)
    }
}

#[test]
fn kv_type_parses_exact_spellings_only() {
    assert_eq!(KvCacheKind::parse("f16"), Some(KvCacheKind::F16));
    assert_eq!(KvCacheKind::parse("q8_0"), Some(KvCacheKind::Q8_0));
    for bad in ["", "F16", "Q8_0", "q8", "q4_0", "bf16", " f16", "f16 "] {
        assert_eq!(KvCacheKind::parse(bad), None, "{bad:?}");
    }
    assert_eq!(KvCacheKind::default(), KvCacheKind::F16);
    assert_eq!(ContextShape::new(1).kv_type, KvCacheKind::F16);
    for kind in [KvCacheKind::F16, KvCacheKind::Q8_0] {
        assert_eq!(KvCacheKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn only_quantized_v_requires_flash_attention() {
    assert!(!KvCacheKind::F16.requires_flash_attention());
    assert!(KvCacheKind::Q8_0.requires_flash_attention());
}

#[test]
fn cache_bytes_follow_the_block_layout() {
    assert_eq!(KvCacheKind::F16.cache_bytes(64, 64), Some(128));
    // 64 elements = two 34-byte blocks.
    assert_eq!(KvCacheKind::Q8_0.cache_bytes(64, 64), Some(68));
    assert_eq!(
        KvCacheKind::Q8_0.cache_bytes(32 * 1000, 128),
        Some(34 * 1000)
    );
    // A row the 32-element block cannot divide is refused, never padded.
    assert_eq!(KvCacheKind::Q8_0.cache_bytes(80, 80), None);
    assert_eq!(KvCacheKind::Q8_0.cache_bytes(0, 0), None);
    assert_eq!(KvCacheKind::F16.cache_bytes(u64::MAX, 64), None);
    assert_eq!(KvCacheKind::Q8_0.cache_bytes(u64::MAX, 64), None);
}

#[test]
fn q8_0_estimate_is_smaller_by_exactly_the_kv_saving() {
    let dims = qwen();
    let f16 = working_memory_estimate(&dims, &shape(KvCacheKind::F16));
    let q8 = working_memory_estimate(&dims, &shape(KvCacheKind::Q8_0));
    assert!(q8 < f16, "q8_0 {q8} must be below f16 {f16}");
    // Raw KV elements: layers * n_ctx * kv_heads * (head_k + head_v).
    let elements: u64 = 24 * 4096 * 2 * (64 + 64);
    let saving_raw = elements * 2 - elements * 34 / 32;
    // The x1.125 margin applies to the whole raw sum; allow its rounding.
    let saving = (f16 - q8) as u64;
    let expected = saving_raw * 9 / 8;
    assert!(saving.abs_diff(expected) <= 2, "{saving} vs {expected}");
}

#[test]
fn q8_0_refuses_head_lengths_the_block_cannot_divide() {
    let dims = ModelDims {
        head_k: Some(80),
        head_v: Some(80),
        ..qwen()
    };
    assert_ne!(
        working_memory_estimate(&dims, &shape(KvCacheKind::F16)),
        usize::MAX
    );
    assert_eq!(
        working_memory_estimate(&dims, &shape(KvCacheKind::Q8_0)),
        usize::MAX
    );
}

#[test]
fn prefix_policy_does_not_change_the_estimate() {
    let dims = qwen();
    let plain = shape(KvCacheKind::F16);
    let reuse = ContextShape {
        prefix_cache: true,
        ..plain
    };
    assert_eq!(
        working_memory_estimate(&dims, &plain),
        working_memory_estimate(&dims, &reuse)
    );
}

#[cfg(feature = "gguf")]
#[test]
fn context_params_carry_the_kv_type_for_k_and_v() {
    use llama_cpp_2::context::params::KvCacheType;
    for (kind, native) in [
        (KvCacheKind::F16, KvCacheType::F16),
        (KvCacheKind::Q8_0, KvCacheType::Q8_0),
    ] {
        let params = shape(kind).params(4);
        assert_eq!(params.type_k(), native);
        assert_eq!(params.type_v(), native);
    }
}
