//! Mixture-of-experts weight placement for GGUF GPU offload
//! (`GG_CORE_MOE_EXPERTS`).
//!
//! `Gpu` (the default) leaves llama.cpp's placement untouched: routed-expert
//! tensors follow their layer onto the GPU like every other weight. `Cpu`
//! adds one llama.cpp tensor buffer-type override that keeps the routed
//! expert tensors (`blk.N.ffn_{up,down,gate,gate_up}_{,ch}exps`) in host
//! memory while attention, norms, shared experts and the KV cache follow the
//! requested `n_gpu_layers`. `Cpu` is accepted only for a CUDA GGUF build
//! with GPU layer offload; it is not natively qualified.

#![cfg_attr(not(feature = "gguf"), allow(dead_code))]

use std::ffi::CStr;

/// Where routed MoE expert weights live when layers are offloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoeExpertPlacement {
    /// llama.cpp's own placement (unchanged pre-existing behaviour).
    #[default]
    Gpu,
    /// Routed expert tensors stay in host memory (llama.cpp buft override).
    Cpu,
}

/// llama.cpp `LLM_FFN_EXPS_REGEX` (common/common.h), matched with
/// `std::regex_search` against each tensor name. llama-cpp-2's own
/// `add_cpu_moe_override` omits the fused `gate_up` tensor, so GG-CORE passes
/// the full upstream pattern through `add_cpu_buft_override` instead.
pub(crate) const MOE_EXPERT_TENSOR_PATTERN: &CStr = c"\\.ffn_(up|down|gate|gate_up)_(ch|)exps";

/// Every literal infix [`MOE_EXPERT_TENSOR_PATTERN`] can match.
const EXPERT_INFIXES: [&str; 8] = [
    ".ffn_up_exps",
    ".ffn_down_exps",
    ".ffn_gate_exps",
    ".ffn_gate_up_exps",
    ".ffn_up_chexps",
    ".ffn_down_chexps",
    ".ffn_gate_chexps",
    ".ffn_gate_up_chexps",
];

/// Pure-Rust equivalent of the override regex (substring search), used by
/// the pre-weight projection to decide which bytes stay in host memory.
pub(crate) fn is_expert_tensor(name: &str) -> bool {
    EXPERT_INFIXES.iter().any(|infix| name.contains(infix))
}

impl MoeExpertPlacement {
    /// Strict parse of `GG_CORE_MOE_EXPERTS`: exactly `gpu` or `cpu`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "gpu" => Some(Self::Gpu),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }

    /// The environment spelling (`gpu`, `cpu`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }

    /// `Cpu` needs a compiled CUDA GGUF path and GPU layer offload: without
    /// offload every weight is already on the CPU and the override would be
    /// a silent no-op, and the Metal path has no qualified override evidence.
    pub fn validate(self, n_gpu_layers: u32, cuda_compiled: bool) -> Result<(), &'static str> {
        match self {
            Self::Gpu => Ok(()),
            Self::Cpu if !cuda_compiled => Err(
                "MoE expert placement `cpu` requires a gguf-cuda build; refusing a silent no-op",
            ),
            Self::Cpu if n_gpu_layers == 0 => {
                Err("MoE expert placement `cpu` requires GPU layer offload (n_gpu_layers > 0)")
            }
            Self::Cpu => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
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
}
