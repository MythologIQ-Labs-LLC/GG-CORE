//! Expert split rule and hint tests (sidecar of `offload_moe_fit.rs`).

use super::*;

fn t(name: &str, bytes: u64) -> TensorExtent {
    TensorExtent {
        name: name.into(),
        bytes,
    }
}

/// Three blocks of 10 + 100 expert bytes, 5 output bytes.
fn moe() -> Vec<TensorExtent> {
    let mut tensors = vec![t("output.weight", 5)];
    for block in 0..3 {
        tensors.push(t(&format!("blk.{block}.attn_q.weight"), 10));
        tensors.push(t(&format!("blk.{block}.ffn_up_exps.weight"), 100));
    }
    tensors
}

fn all_layers() -> Placement {
    Placement {
        n_layer: 3,
        n_gpu_layers: 99,
        moe_experts: MoeExpertPlacement::Gpu,
    }
}

fn fit(tensors: &[TensorExtent], placement: &Placement, room: usize) -> Option<String> {
    smallest_fit(tensors, placement, 3, 1, |need| need <= room).map(|p| p.to_string())
}

#[test]
fn the_smallest_host_share_that_fits_is_named() {
    // cpu:1 needs 35 dense + 200 experts + 100 staging + 1 context.
    let tensors = moe();
    assert_eq!(fit(&tensors, &all_layers(), 336).as_deref(), Some("cpu:1"));
    assert_eq!(fit(&tensors, &all_layers(), 335).as_deref(), Some("cpu:2"));
    assert_eq!(fit(&tensors, &all_layers(), 136).as_deref(), Some("cpu"));
    assert_eq!(fit(&tensors, &all_layers(), 135), None);
}

#[test]
fn an_expert_block_past_the_layer_count_is_reachable() {
    let mut tensors = moe();
    tensors.push(t("blk.3.ffn_up_exps.weight", 1000));
    // cpu:3 leaves the MTP block on the device; only `cpu` moves it.
    assert_eq!(fit(&tensors, &all_layers(), 1136).as_deref(), Some("cpu:3"));
    assert_eq!(fit(&tensors, &all_layers(), 1100).as_deref(), Some("cpu"));
}

#[test]
fn a_split_that_moves_nothing_is_never_suggested() {
    let partial = Placement {
        n_gpu_layers: 2,
        ..all_layers()
    };
    // Only block 2 is offloaded, so cpu:1 and cpu:2 change nothing.
    let tensors = moe();
    assert_eq!(
        fit(&tensors, &partial, usize::MAX).as_deref(),
        Some("cpu"),
        "blocks 0 and 1 are already in host memory"
    );
}

#[test]
fn hint_text_covers_fit_no_fit_and_dense_models() {
    let tensors = moe();
    let yes = hint(&tensors, &all_layers(), Some(3), 1, |need| need <= 336);
    assert!(yes.contains("GG_CORE_MOE_EXPERTS=cpu:1 "), "{yes}");
    assert!(yes.contains("GG_CORE_MAX_CONCURRENT"), "{yes}");
    let no = hint(&tensors, &all_layers(), Some(3), 1, |_| false);
    assert!(no.contains("no expert split fits"), "{no}");
    let dense = [t("blk.0.attn_q.weight", 10)];
    assert_eq!(hint(&dense, &all_layers(), Some(3), 1, |_| false), "");
}

fn check(
    moe_experts: MoeExpertPlacement,
    n_gpu_layers: u32,
    devices: usize,
) -> Result<(), &'static str> {
    let placement = Placement {
        n_gpu_layers,
        moe_experts,
        ..all_layers()
    };
    check_split(&moe(), &placement, Some(3), devices)
}

#[test]
fn experts_on_several_devices_and_no_op_splits_refuse() {
    use MoeExpertPlacement::{Cpu, CpuBlocks, Gpu};
    assert!(check(Gpu, 4, 1).is_ok() && check(Gpu, 4, 2).is_err());
    assert!(check(CpuBlocks(1), 4, 1).is_ok() && check(CpuBlocks(1), 4, 2).is_err());
    assert!(check(Cpu, 4, 2).is_ok());
    // Two layers: output and block 2. Splits up to 2 move nothing.
    assert!(check(CpuBlocks(2), 2, 1).is_err());
    assert!(check(CpuBlocks(3), 2, 1).is_ok());
}

/// Forty layers plus one MTP block, ten offloaded: native starts at block 32.
#[test]
fn native_offload_counts_the_mtp_block() {
    let tensors: Vec<_> = (0..41)
        .map(|b| t(&format!("blk.{b}.ffn_up_exps.weight"), 100))
        .collect();
    let at = |moe_experts, n_gpu_layers| Placement {
        n_layer: 40,
        n_gpu_layers,
        moe_experts,
    };
    let check = |n, layers| {
        let placement = at(MoeExpertPlacement::CpuBlocks(n), layers);
        check_split(&tensors, &placement, Some(41), 1)
    };
    assert!(check(32, 10).is_err() && check(33, 10).is_ok());
    assert!(
        check(41, 1).is_err(),
        "only the unloaded MTP block would move"
    );
    let hinted = smallest_fit(&tensors, &at(MoeExpertPlacement::Gpu, 10), 41, 1, |_| true);
    assert_eq!(hinted, Some(MoeExpertPlacement::CpuBlocks(33)));
}

#[test]
fn an_unknown_block_count_refuses_a_split_and_gives_no_hint() {
    let split = Placement {
        moe_experts: MoeExpertPlacement::CpuBlocks(1),
        ..all_layers()
    };
    assert!(check_split(&moe(), &split, None, 1).is_err());
    assert!(check_split(&moe(), &all_layers(), None, 1).is_ok());
    assert_eq!(hint(&moe(), &all_layers(), None, 1, |_| true), "");
}

#[test]
fn a_dense_model_is_not_subject_to_expert_rules() {
    let split = Placement {
        moe_experts: MoeExpertPlacement::CpuBlocks(1),
        ..all_layers()
    };
    assert!(check_split(&[], &split, None, 2).is_ok());
}
