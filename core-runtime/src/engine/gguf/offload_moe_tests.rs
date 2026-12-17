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
