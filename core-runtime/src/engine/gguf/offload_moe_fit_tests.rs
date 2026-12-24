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

const MIB: u64 = 1024 * 1024;

/// Qwen4-35B-A3B IQ3_XXS as measured: expert MiB per block (40 is MTP), and
/// 1,858 MiB of other device weights.
fn qwen4() -> Vec<TensorExtent> {
    let experts = [
        242, 178, 206, 246, 242, 258, 274, 330, 262, 242, 262, 274, 230, 306, 242, 330, 330, 274,
        274, 330, 330, 330, 258, 330, 330, 330, 246, 330, 246, 330, 330, 330, 330, 274, 306, 302,
        330, 294, 330, 330, 432,
    ];
    let mut tensors = vec![t("output.weight", 1858 * MIB)];
    for (block, mib) in experts.iter().enumerate() {
        tensors.push(t(&format!("blk.{block}.ffn_up_exps.weight"), mib * MIB));
    }
    tensors
}

fn qwen4_hint(physical: Physical) -> String {
    let placement = Placement {
        n_layer: 40,
        ..all_layers()
    };
    let mib = MIB as usize;
    let backend = (15_037 * mib, 16_276 * mib);
    hint(
        &qwen4(),
        &placement,
        Some(41),
        1908 * mib,
        backend,
        |total| {
            assert_eq!(total, backend.1);
            physical
        },
    )
}

#[test]
fn the_physical_reading_decides_when_it_is_lower() {
    let free = |mib: u64| Physical::Free((mib * MIB) as usize);
    // The measured failure: CUDA's own figure alone names cpu:11.
    let blind = qwen4_hint(Physical::NotSeparate);
    assert!(blind.contains("=cpu:11 "), "{blind}");
    let seen = qwen4_hint(free(13_407));
    assert!(seen.contains("=cpu:17 "), "{seen}");
    let less = qwen4_hint(free(13_200));
    assert!(less.contains("=cpu:18 "), "{less}");
    assert_eq!(qwen4_hint(free(16_000)), blind, "never above CUDA's figure");
}

#[test]
fn an_unreadable_physical_figure_is_stated() {
    let text = qwen4_hint(Physical::Unreadable);
    assert!(text.contains("=cpu:11 ") && text.contains("a larger N may be needed"));
    assert!(!qwen4_hint(Physical::NotSeparate).contains("larger N"));
    let context = usize::MAX / 2;
    let none = hint(&qwen4(), &all_layers(), Some(41), context, (5, 9), |_| {
        Physical::Unreadable
    });
    assert!(none.contains("could not be read") && !none.contains("larger N"));
}

#[test]
fn no_fit_names_the_reading_it_was_judged_on() {
    let none = qwen4_hint(Physical::Free(1000));
    assert!(none.contains("no expert split fits 1000 bytes"), "{none}");
}

#[test]
fn nothing_is_read_when_no_hint_is_written() {
    let dense = [t("blk.0.attn_q.weight", 10)];
    let unread = |_| -> Physical { panic!("must not read the device") };
    assert_eq!(hint(&dense, &all_layers(), Some(3), 1, (5, 9), unread), "");
    assert_eq!(hint(&moe(), &all_layers(), None, 1, (5, 9), unread), "");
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
fn an_unknown_block_count_refuses_a_split() {
    let split = Placement {
        moe_experts: MoeExpertPlacement::CpuBlocks(1),
        ..all_layers()
    };
    assert!(check_split(&moe(), &split, None, 1).is_err());
    assert!(check_split(&moe(), &all_layers(), None, 1).is_ok());
}

#[test]
fn a_dense_model_is_not_subject_to_expert_rules() {
    let split = Placement {
        moe_experts: MoeExpertPlacement::CpuBlocks(1),
        ..all_layers()
    };
    assert!(check_split(&[], &split, None, 2).is_ok());
}
