//! Expert placement policy tests (sidecar of `offload_moe_policy.rs`).

use super::*;

#[test]
fn parse_is_strict_and_round_trips() {
    for placement in [MoeExpertPlacement::Gpu, MoeExpertPlacement::Cpu] {
        assert_eq!(
            MoeExpertPlacement::parse(placement.as_str()),
            Some(placement)
        );
    }
    for bad in ["", "GPU", "Cpu", " cpu", "cpu ", "host", "auto", "1"] {
        assert_eq!(MoeExpertPlacement::parse(bad), None, "{bad:?}");
    }
    assert_eq!(MoeExpertPlacement::default(), MoeExpertPlacement::Gpu);
}

#[test]
fn cpu_placement_requires_cuda_and_offload() {
    use MoeExpertPlacement::{Cpu, Gpu};
    for (layers, cuda) in [(0, false), (0, true), (8, false), (8, true)] {
        assert!(Gpu.validate(layers, cuda).is_ok());
    }
    assert!(Cpu.validate(8, true).is_ok());
    assert!(Cpu.validate(0, true).is_err());
    assert!(Cpu.validate(8, false).is_err());
    assert!(Cpu.validate(0, false).is_err());
}

#[test]
fn expert_matcher_mirrors_the_upstream_override_pattern() {
    let pattern = MOE_EXPERT_TENSOR_PATTERN.to_str().expect("ascii pattern");
    assert_eq!(pattern, "\\.ffn_(up|down|gate|gate_up)_(ch|)exps");
    for name in [
        "blk.0.ffn_up_exps.weight",
        "blk.3.ffn_down_exps.weight",
        "blk.12.ffn_gate_exps.weight",
        "blk.7.ffn_gate_up_exps.weight",
        "blk.1.ffn_down_chexps.weight",
    ] {
        assert!(is_expert_tensor(name), "{name}");
    }
    for name in [
        "blk.0.ffn_up.weight",
        "blk.0.ffn_up_shexp.weight",
        "blk.0.ffn_gate_inp.weight",
        "blk.0.attn_q.weight",
        "token_embd.weight",
        "output.weight",
        "blk.0.ffn_exps.weight",
    ] {
        assert!(!is_expert_tensor(name), "{name}");
    }
}

#[test]
fn block_counts_parse_strictly_and_round_trip() {
    for (text, n) in [("cpu:1", 1), ("cpu:27", 27), ("cpu:512", 512)] {
        let parsed = MoeExpertPlacement::parse(text);
        assert_eq!(parsed, Some(MoeExpertPlacement::CpuBlocks(n)));
        assert_eq!(parsed.unwrap().to_string(), text);
    }
    for bad in [
        "cpu:",
        "cpu:0",
        "cpu:01",
        "cpu:+1",
        "cpu:-1",
        "cpu: 1",
        "cpu:1 ",
        "cpu:513",
        "cpu:1.0",
        "cpu:99999999999999999999999",
        "gpu:1",
        "CPU:1",
        "cpu1",
    ] {
        assert_eq!(MoeExpertPlacement::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn block_placement_requires_cuda_offload_and_a_valid_count() {
    use MoeExpertPlacement::CpuBlocks;
    assert!(CpuBlocks(1).validate(8, true).is_ok());
    assert!(CpuBlocks(MAX_CPU_BLOCKS).validate(8, true).is_ok());
    assert!(CpuBlocks(0).validate(8, true).is_err());
    assert!(CpuBlocks(MAX_CPU_BLOCKS + 1).validate(8, true).is_err());
    assert!(CpuBlocks(1).validate(0, true).is_err());
    assert!(CpuBlocks(1).validate(8, false).is_err());
}
