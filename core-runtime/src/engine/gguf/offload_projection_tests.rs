//! Model-free pre-weight projection tests: llama.cpp's layer rule, tied
//! output, MoE host placement, op-offload staging and overflow refusal.

use super::*;
use crate::engine::gpu_admission::admit_gpu_working_set;

const MIB: u64 = 1024 * 1024;
const GIB: usize = 1024 * 1024 * 1024;

fn t(name: &str, bytes: u64) -> TensorExtent {
    TensorExtent {
        name: name.into(),
        bytes,
    }
}

/// Three repeating layers of 100 MiB each, 50 MiB embedding, 60 MiB output.
fn dense() -> Vec<TensorExtent> {
    vec![
        t("token_embd.weight", 50 * MIB),
        t("blk.0.attn_q.weight", 40 * MIB),
        t("blk.0.ffn_up.weight", 60 * MIB),
        t("blk.1.attn_q.weight", 40 * MIB),
        t("blk.1.ffn_up.weight", 60 * MIB),
        t("blk.2.attn_q.weight", 40 * MIB),
        t("blk.2.ffn_up.weight", 60 * MIB),
        t("output_norm.weight", MIB),
        t("output.weight", 60 * MIB),
    ]
}

fn place(n_gpu_layers: u32, moe_experts: MoeExpertPlacement) -> Placement {
    Placement {
        n_layer: 3,
        n_gpu_layers,
        moe_experts,
    }
}

fn gpu(n_gpu_layers: u32) -> Placement {
    place(n_gpu_layers, MoeExpertPlacement::Gpu)
}

#[test]
fn zero_layers_project_nothing_onto_the_device() {
    assert_eq!(
        project(&dense(), &gpu(0)),
        Some(WeightProjection::default())
    );
}

#[test]
fn output_layer_is_offloaded_first_then_the_last_repeating_layers() {
    let output = 61 * MIB;
    let one = project(&dense(), &gpu(1)).unwrap();
    assert_eq!(one.device_bytes, output);
    assert_eq!(one.staging_bytes, 100 * MIB, "a CPU layer may be staged");
    let two = project(&dense(), &gpu(2)).unwrap();
    assert_eq!(two.device_bytes, output + 100 * MIB);
    let all = project(&dense(), &gpu(4)).unwrap();
    assert_eq!(all.device_bytes, output + 300 * MIB);
    assert_eq!(all.staging_bytes, 0, "nothing host-resident to stage");
    assert_eq!(project(&dense(), &gpu(u32::MAX)), Some(all));
}

#[test]
fn input_embeddings_never_count_but_a_tied_output_does() {
    let mut tied = dense();
    tied.retain(|tensor| tensor.name != "output.weight");
    let all = project(&tied, &gpu(4)).unwrap();
    assert_eq!(all.device_bytes, MIB + 300 * MIB + 50 * MIB);
}

#[test]
fn unknown_and_out_of_range_names_count_against_the_device() {
    let mut odd = dense();
    odd.push(t("rope_freqs.weight", MIB));
    odd.push(t("blk.9.nextn.weight", 2 * MIB));
    odd.push(t("blk.x.weird", 3 * MIB));
    let one = project(&odd, &gpu(1)).unwrap();
    assert_eq!(one.device_bytes, 61 * MIB + 6 * MIB);
}

fn moe() -> Vec<TensorExtent> {
    let mut tensors = dense();
    for layer in 0..3 {
        tensors.push(t(&format!("blk.{layer}.ffn_gate_inp.weight"), MIB));
        tensors.push(t(&format!("blk.{layer}.ffn_up_exps.weight"), 500 * MIB));
        tensors.push(t(&format!("blk.{layer}.ffn_down_exps.weight"), 500 * MIB));
        tensors.push(t(&format!("blk.{layer}.ffn_up_shexp.weight"), 10 * MIB));
    }
    tensors
}

#[test]
fn cpu_expert_placement_moves_only_routed_experts_to_host() {
    let on_gpu = project(&moe(), &gpu(4)).unwrap();
    let on_host = project(&moe(), &place(4, MoeExpertPlacement::Cpu)).unwrap();
    assert_eq!(on_gpu.device_bytes, 361 * MIB + 3 * 1011 * MIB);
    assert_eq!(on_gpu.host_expert_bytes, 0);
    assert_eq!(on_host.device_bytes, 361 * MIB + 3 * 11 * MIB);
    assert_eq!(on_host.host_expert_bytes, 3 * 1000 * MIB);
    assert_eq!(on_host.staging_bytes, 1000 * MIB, "one layer's experts");
}

#[test]
fn experts_of_cpu_layers_are_not_counted_as_host_expert_bytes_twice() {
    let partial = project(&moe(), &place(2, MoeExpertPlacement::Cpu)).unwrap();
    assert_eq!(partial.host_expert_bytes, 1000 * MIB, "only device layer 2");
    assert_eq!(partial.staging_bytes, 1111 * MIB, "CPU layers 0 and 1");
}

#[test]
fn overflowing_sums_refuse() {
    let huge = vec![t("output.weight", u64::MAX), t("blk.0.attn_q.weight", 1)];
    assert_eq!(project(&huge, &gpu(4)), None);
}

#[test]
fn demand_adds_context_and_refuses_unbounded_estimates() {
    let projection = WeightProjection {
        device_bytes: 1000,
        host_expert_bytes: 7,
        staging_bytes: 24,
    };
    assert_eq!(device_demand(&projection, 100), Some(1124));
    assert_eq!(device_demand(&projection, 0), None);
    assert_eq!(device_demand(&projection, usize::MAX), None);
    let saturated = WeightProjection {
        device_bytes: u64::MAX,
        ..projection
    };
    assert_eq!(device_demand(&saturated, 1), None);
}

#[test]
fn projected_weights_refuse_before_allocation_when_vram_is_short() {
    // 12 GiB free of 16 GiB keeps a 1.6 GiB reserve: ~10.4 GiB usable.
    let device = [(12 * GIB, 16 * GIB)];
    let fits = WeightProjection {
        device_bytes: 8 * GIB as u64,
        ..WeightProjection::default()
    };
    let demand = device_demand(&fits, GIB).unwrap();
    assert!(admit_gpu_working_set(demand, &device).is_ok());
    let too_big = WeightProjection {
        device_bytes: 10 * GIB as u64,
        ..fits
    };
    let demand = device_demand(&too_big, GIB).unwrap();
    assert!(admit_gpu_working_set(demand, &device).is_err());
}

#[test]
fn per_slot_staging_is_retained_and_checked_for_overflow() {
    assert_eq!(context_with_staging(100, 24), Some(124));
    assert_eq!(context_with_staging(100, 0), Some(100));
    assert_eq!(context_with_staging(0, 24), None);
    assert_eq!(context_with_staging(usize::MAX, 0), None);
    assert_eq!(context_with_staging(usize::MAX - 24, 24), None);
    assert_eq!(context_with_staging(usize::MAX - 24, 25), None);
}

#[test]
fn a_block_split_moves_only_the_first_blocks_and_conserves_bytes() {
    let on_gpu = project(&moe(), &gpu(4)).unwrap();
    for n in 1..=3u32 {
        let split = project(&moe(), &place(4, MoeExpertPlacement::CpuBlocks(n))).unwrap();
        assert_eq!(split.host_expert_bytes, u64::from(n) * 1000 * MIB);
        assert_eq!(
            split.device_bytes + split.host_expert_bytes,
            on_gpu.device_bytes
        );
        assert_eq!(split.staging_bytes, 1000 * MIB);
    }
    let all = project(&moe(), &place(4, MoeExpertPlacement::CpuBlocks(3)));
    assert_eq!(all, project(&moe(), &place(4, MoeExpertPlacement::Cpu)));
}

#[test]
fn a_block_split_leaves_an_mtp_block_on_the_device() {
    let mut tensors = moe();
    tensors.push(t("blk.3.ffn_up_exps.weight", 7 * MIB));
    let split = project(&tensors, &place(4, MoeExpertPlacement::CpuBlocks(3))).unwrap();
    let cpu = project(&tensors, &place(4, MoeExpertPlacement::Cpu)).unwrap();
    assert_eq!(split.device_bytes, cpu.device_bytes + 7 * MIB);
}

#[test]
fn a_block_split_below_the_first_offloaded_layer_moves_nothing() {
    let split = project(&moe(), &place(2, MoeExpertPlacement::CpuBlocks(2))).unwrap();
    assert_eq!(split.host_expert_bytes, 0);
    assert_eq!(Some(split), project(&moe(), &gpu(2)));
}
