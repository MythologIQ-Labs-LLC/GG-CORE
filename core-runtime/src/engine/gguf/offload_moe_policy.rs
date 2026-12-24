//! Mixture-of-experts weight placement for GGUF GPU offload
//! (`GG_CORE_MOE_EXPERTS`).
//!
//! `Gpu` (the default) leaves llama.cpp's placement untouched: routed-expert
//! tensors follow their layer onto the GPU like every other weight. `Cpu`
//! adds one llama.cpp tensor buffer-type override that keeps the routed
//! expert tensors (`blk.N.ffn_{up,down,gate,gate_up}_{,ch}exps`) in host
//! memory while attention, norms, shared experts and the KV cache follow the
//! requested `n_gpu_layers`. `CpuBlocks(n)` does so for blocks `0..n` only
//! (llama.cpp `--n-cpu-moe n`); later blocks' experts follow their layer.
//! `Cpu` and `CpuBlocks` are accepted only for a CUDA GGUF build with GPU
//! layer offload; neither is natively qualified.

#![cfg_attr(not(feature = "gguf"), allow(dead_code))]

use std::ffi::CStr;
use std::fmt;

/// Where routed MoE expert weights live when layers are offloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoeExpertPlacement {
    /// llama.cpp's own placement (unchanged pre-existing behaviour).
    #[default]
    Gpu,
    /// Routed expert tensors stay in host memory (llama.cpp buft override).
    Cpu,
    /// Routed expert tensors of blocks `0..n` stay in host memory
    /// (`1..=MAX_CPU_BLOCKS`).
    CpuBlocks(u32),
}

/// Largest accepted `CpuBlocks` count (llama.cpp `LLAMA_MAX_LAYERS`).
pub(crate) const MAX_CPU_BLOCKS: u32 = 512;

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

/// Block index of a `blk.N.` tensor; `None` unless `N` is a plain decimal
/// without sign or leading zero, the only form the native pattern matches.
pub(crate) fn block_index(name: &str) -> Option<u64> {
    let (index, _) = name.strip_prefix("blk.")?.split_once('.')?;
    plain_decimal(index)
}

fn plain_decimal(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let canonical = digits && (text == "0" || !text.starts_with('0'));
    canonical.then(|| text.parse().ok()).flatten()
}

impl MoeExpertPlacement {
    /// Strict parse of `GG_CORE_MOE_EXPERTS`: exactly `gpu`, `cpu` or
    /// `cpu:N` with `N` a plain decimal in `1..=512`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "gpu" => Some(Self::Gpu),
            "cpu" => Some(Self::Cpu),
            _ => value
                .strip_prefix("cpu:")
                .and_then(plain_decimal)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| (1..=MAX_CPU_BLOCKS).contains(n))
                .map(Self::CpuBlocks),
        }
    }

    /// Whether this placement keeps the named tensor in host memory although
    /// its layer is offloaded. The one rule both projections use.
    pub(crate) fn expert_on_host(self, name: &str) -> bool {
        match self {
            Self::Gpu => false,
            Self::Cpu => is_expert_tensor(name),
            Self::CpuBlocks(n) => {
                is_expert_tensor(name) && block_index(name).is_some_and(|b| b < u64::from(n))
            }
        }
    }

    /// The placement family (`gpu`, `cpu`); `Display` gives the full
    /// environment spelling including a block count.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Cpu | Self::CpuBlocks(_) => "cpu",
        }
    }

    /// Host placement needs a compiled CUDA GGUF path and GPU layer offload: without
    /// offload every weight is already on the CPU and the override would be
    /// a silent no-op, and the Metal path has no qualified override evidence.
    pub fn validate(self, n_gpu_layers: u32, cuda_compiled: bool) -> Result<(), &'static str> {
        match self {
            Self::Gpu => Ok(()),
            Self::CpuBlocks(n) if !(1..=MAX_CPU_BLOCKS).contains(&n) => {
                Err("MoE expert placement `cpu:N` requires N in 1..=512")
            }
            _ if !cuda_compiled => Err(
                "MoE expert placement `cpu` requires a gguf-cuda build; refusing a silent no-op",
            ),
            _ if n_gpu_layers == 0 => {
                Err("MoE expert placement `cpu` requires GPU layer offload (n_gpu_layers > 0)")
            }
            _ => Ok(()),
        }
    }
}

impl fmt::Display for MoeExpertPlacement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CpuBlocks(n) => write!(f, "cpu:{n}"),
            other => f.write_str(other.as_str()),
        }
    }
}

#[cfg(test)]
#[path = "offload_moe_policy_tests.rs"]
mod tests;
