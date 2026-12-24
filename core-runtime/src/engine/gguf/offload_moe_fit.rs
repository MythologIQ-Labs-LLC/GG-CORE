//! Rules for expert splits: which ones the projection covers, and which one
//! would have fitted, for the text of a refusal.
//!
//! The hint is advisory: it never changes the configuration or retries, and
//! it covers the weights plus one context at a single free-memory reading.

use super::gguf_dir::TensorExtent;
use super::{block_index, device_demand, is_expert_tensor, project, MoeExpertPlacement, Placement};
use crate::engine::gguf::offload_moe_policy::MAX_CPU_BLOCKS;
use crate::engine::gpu_admission::admit_gpu_working_set;
use crate::engine::gpu_physical::Physical;

/// Whether the file holds any routed expert tensor.
pub(crate) fn has_experts(tensors: &[TensorExtent]) -> bool {
    tensors.iter().any(|t| is_expert_tensor(&t.name))
}

/// Whether the override keeps an offloaded expert of a loaded block in host
/// memory. Native offload counts from `blocks` (`n_layer_all`, with MTP), not
/// from the effective `n_layer` the over-charging projection uses.
fn moves_experts(tensors: &[TensorExtent], placement: &Placement, blocks: u32) -> bool {
    let offloaded = |b: u64| {
        b < u64::from(placement.n_layer)
            && b + u64::from(placement.n_gpu_layers) > u64::from(blocks)
    };
    tensors.iter().any(|t| {
        placement.moe_experts.expert_on_host(&t.name) && block_index(&t.name).is_some_and(offloaded)
    })
}

/// Refuse expert placements the projection does not cover: experts on more
/// than one device (llama.cpp may then keep several copies of the scheduler
/// inputs), and a block split that would silently move nothing.
pub(crate) fn check_split(
    tensors: &[TensorExtent],
    placement: &Placement,
    blocks: Option<u32>,
    devices: usize,
) -> Result<(), &'static str> {
    if placement.moe_experts == MoeExpertPlacement::Cpu || !has_experts(tensors) {
        return Ok(());
    }
    if devices > 1 {
        return Err("MoE experts on the GPU support one device; use GG_CORE_MOE_EXPERTS=cpu");
    }
    if placement.moe_experts == MoeExpertPlacement::Gpu {
        return Ok(());
    }
    let blocks = blocks.ok_or("unknown block count for GG_CORE_MOE_EXPERTS=cpu:N")?;
    if !moves_experts(tensors, placement, blocks) {
        return Err("GG_CORE_MOE_EXPERTS=cpu:N moves no expert tensor at this GPU layer count");
    }
    Ok(())
}

/// The placement keeping the fewest expert blocks in host memory that `fits`.
/// Blocks past `n_layer` (MTP) count too; `cpu` is tried last.
pub(crate) fn smallest_fit(
    tensors: &[TensorExtent],
    placement: &Placement,
    blocks: u32,
    context_bytes: usize,
    fits: impl Fn(usize) -> bool,
) -> Option<MoeExpertPlacement> {
    let last = tensors
        .iter()
        .filter(|t| is_expert_tensor(&t.name))
        .filter_map(|t| block_index(&t.name))
        .max()?;
    let largest = u32::try_from(last).ok()?.min(MAX_CPU_BLOCKS);
    (1..=largest)
        .map(MoeExpertPlacement::CpuBlocks)
        .chain([MoeExpertPlacement::Cpu])
        .find(|&moe_experts| {
            let candidate = Placement {
                moe_experts,
                ..*placement
            };
            moves_experts(tensors, &candidate, blocks)
                .then(|| project(tensors, &candidate))
                .flatten()
                .and_then(|p| device_demand(&p, context_bytes))
                .is_some_and(&fits)
        })
}

/// Text appended to a refusal; empty for a model without routed experts or
/// with an unknown block count. `backend` is the device's `(free, total)`
/// that refused; `physical` is read only when a hint is written, and the
/// lower free figure decides, since the backend's may omit other programs.
pub(crate) fn hint(
    tensors: &[TensorExtent],
    placement: &Placement,
    blocks: Option<u32>,
    context_bytes: usize,
    backend: (usize, usize),
    physical: impl FnOnce(usize) -> Physical,
) -> String {
    let Some(blocks) = blocks.filter(|_| has_experts(tensors)) else {
        return String::new();
    };
    let (free, total) = backend;
    let reading = physical(total);
    let device = [(reading.limit(free), total)];
    let fits = |need| admit_gpu_working_set(need, &device).is_ok();
    let caveat = match reading {
        Physical::Unreadable => "; GPU memory held by other programs could not be read",
        Physical::Free(_) | Physical::NotSeparate => "",
    };
    let larger = if caveat.is_empty() {
        ""
    } else {
        ", so a larger N may be needed"
    };
    match smallest_fit(tensors, placement, blocks, context_bytes, fits) {
        Some(split) => format!(
            "; with {} bytes of GPU memory read as free, GG_CORE_MOE_EXPERTS={split} would fit the \
             weights plus one context (GG_CORE_MAX_CONCURRENT contexts are checked separately)\
             {caveat}{larger}",
            device[0].0
        ),
        None => format!(
            "; no expert split fits {} bytes read as free less the driver reserve{caveat}",
            device[0].0
        ),
    }
}

#[cfg(test)]
#[path = "offload_moe_fit_tests.rs"]
mod tests;
