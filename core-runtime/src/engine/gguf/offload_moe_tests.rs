//! Expert metadata validation tests (sidecar of `offload_moe.rs`).

use super::*;

fn lookup<'a>(pairs: &'a [(&'a str, u64)]) -> impl Fn(&str) -> Option<u64> + 'a {
    move |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

#[test]
fn mixtral_style_metadata_falls_back_to_the_dense_ffn_width() {
    let shape = moe_shape(lookup(&[
        ("expert_count", 8),
        ("expert_used_count", 2),
        ("feed_forward_length", 14336),
    ]))
    .expect("valid MoE metadata");
    assert_eq!(shape.n_ff_exp, 14336);
    assert_eq!((shape.n_shared, shape.n_ff_shexp), (0, 0));
    assert_eq!(shape.rows(4096), Some(3 * 2 * 14336 + 2 * 4096 + 8));
}

#[test]
fn shared_experts_and_explicit_expert_width_are_counted() {
    let shape = moe_shape(lookup(&[
        ("expert_count", 64),
        ("expert_used_count", 6),
        ("expert_feed_forward_length", 1408),
        ("expert_shared_feed_forward_length", 2816),
        ("feed_forward_length", 10944),
    ]))
    .unwrap();
    assert_eq!(shape.n_shared, 1);
    assert_eq!(
        shape.rows(2048),
        Some(3 * 6 * 1408 + 6 * 2048 + 64 + 3 * 2816)
    );
}

#[test]
fn missing_or_inconsistent_expert_metadata_refuses() {
    for pairs in [
        &[("expert_used_count", 2), ("feed_forward_length", 8)][..],
        &[("expert_count", 0), ("expert_used_count", 0)][..],
        &[("expert_count", 4), ("expert_used_count", 5)][..],
        &[("expert_count", 4), ("expert_used_count", 0)][..],
        &[("expert_count", 4), ("expert_used_count", 2)][..],
    ] {
        assert_eq!(moe_shape(lookup(pairs)), None, "{pairs:?}");
    }
}

#[test]
fn row_arithmetic_overflow_refuses() {
    let shape = MoeShape {
        n_expert: 1,
        n_used: u64::MAX,
        n_ff_exp: 2,
        n_ff_shexp: 0,
        n_shared: 0,
    };
    assert_eq!(shape.rows(1), None);
}

/// A synthetic one-tensor GGUF with `head_count` as a scalar or an array.
fn dense_file(per_layer_heads: bool) -> tempfile::NamedTempFile {
    use crate::engine::gguf::offload_projection::gguf_dir::tests::Synth;
    use std::io::Write;
    const TYPE_ARRAY: u32 = 9;
    let mut heads = 5u32.to_le_bytes().to_vec(); // i32 elements
    heads.extend_from_slice(&2u64.to_le_bytes());
    heads.extend_from_slice(&8i32.to_le_bytes());
    heads.extend_from_slice(&32i32.to_le_bytes());
    let synth = Synth::new().kv_u32("llama.feed_forward_length", 64);
    let synth = if per_layer_heads {
        synth.kv_raw("llama.attention.head_count", TYPE_ARRAY, &heads)
    } else {
        synth.kv_u32("llama.attention.head_count", 8)
    };
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    let bytes = synth.tensor("token_embd.weight", 32).build();
    file.write_all(&bytes).expect("write synthetic GGUF");
    file
}

#[test]
fn a_per_layer_dense_dimension_in_the_file_refuses_the_dense_estimate() {
    let scalar = dense_file(false);
    assert!(scalar_only(scalar.path(), "llama", &DENSE_KEYS, &[]).is_some());
    let per_layer = dense_file(true);
    assert!(scalar_only(per_layer.path(), "llama", &DENSE_KEYS, &[]).is_none());
}

#[test]
fn an_unreadable_file_is_not_proof_of_scalar_dimensions() {
    let missing = std::path::Path::new("definitely/not/a/model.gguf");
    assert!(scalar_only(missing, "llama", &DENSE_KEYS, &[]).is_none());
}

#[test]
fn gpu_expert_weights_use_only_the_hybrid_allowlist_under_cuda_offload() {
    use MoeExpertPlacement::{Cpu, CpuBlocks, Gpu};
    for placement in [Gpu, CpuBlocks(4)] {
        assert_eq!(bounds_for(placement, true, true), (false, true));
        for (offload, cuda) in [(false, true), (true, false), (false, false)] {
            let bounds = bounds_for(placement, offload, cuda);
            assert_eq!(bounds, (false, false), "{placement} {offload} {cuda}");
        }
    }
    assert_eq!(bounds_for(Cpu, true, true), (true, true));
}

#[test]
fn an_indexer_cache_or_value_experts_refuse_the_generic_bound() {
    for key in UNMODELLED_KEYS {
        assert!(has_unmodelled(|k| (k == key).then(|| "0".into())), "{key}");
    }
    assert!(!has_unmodelled(
        |k| (k == "expert_count").then(|| "8".into())
    ));
}

#[test]
fn an_unstated_shared_expert_width_is_not_counted_as_present() {
    let stated = |shared: u64, count: u64| {
        moe_shape(lookup(&[
            ("expert_count", 256),
            ("expert_used_count", 8),
            ("expert_feed_forward_length", 512),
            ("expert_shared_feed_forward_length", shared),
            ("expert_shared_count", count),
        ]))
        .unwrap()
        .has_shared()
    };
    assert!(stated(512, 1));
    assert!(!stated(0, 1) && !stated(512, 0));
}

#[test]
fn a_late_refusal_advises_only_models_with_experts_on_the_device() {
    use MoeExpertPlacement::{Cpu, CpuBlocks, Gpu};
    for placement in [Gpu, CpuBlocks(11)] {
        assert!(advice_for(placement, true).contains("larger N"));
        assert_eq!(advice_for(placement, false), "");
    }
    assert_eq!(advice_for(Cpu, true), "");
}
