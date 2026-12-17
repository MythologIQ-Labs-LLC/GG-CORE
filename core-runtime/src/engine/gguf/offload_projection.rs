//! Pre-weight GPU device-memory projection (review note N2).
//!
//! Before llama.cpp allocates any weight, GG-CORE projects how many bytes
//! the requested `n_gpu_layers` (and MoE expert placement) commit to each
//! eligible GPU, from the file's tensor directory (`offload_gguf_dir.rs`)
//! and llama.cpp's own layer rule (`llama-model.cpp`, `load_tensors`):
//!
//! * `i_gpu_start = max(n_layer + 1 - n_gpu_layers, 0)`; repeating layer
//!   `il` is on the GPU iff `il >= i_gpu_start`, and the output layer
//!   (`il == n_layer`) is on the GPU whenever `n_gpu_layers >= 1`;
//! * input tensors (token/position/type embeddings) always stay on the CPU;
//! * any other non-`blk.N` tensor is treated as output (GPU) — unknown
//!   names count against the device, never for free;
//! * a model without `output.weight` gets a tied copy of
//!   `token_embd.weight` on the output device, counted again;
//! * with `MoeExpertPlacement::Cpu`, routed expert tensors stay in host
//!   memory (they are already inside the host-RAM model-size reservation);
//! * llama.cpp's op offload may stage one host-resident layer's weights in
//!   the GPU compute buffer for large batches, so the largest host-resident
//!   per-layer total is added as `staging_bytes`.
//!
//! Every extent is an upper bound, every sum is overflow-checked, and the
//! total is projected onto an explicit native layer split at admission.
//! This is a conservative refusal gate, not proof that a load fits: the post-weight
//! check remains as the second line, and native qualification is pending.

#![cfg_attr(not(feature = "gguf"), allow(dead_code))]

use std::collections::BTreeMap;

use super::offload_moe_policy::{is_expert_tensor, MoeExpertPlacement};

#[path = "offload_gguf_dir.rs"]
pub(crate) mod gguf_dir;
#[path = "offload_gguf_split.rs"]
pub(crate) mod gguf_split;

use gguf_dir::TensorExtent;

const INPUT_PREFIXES: [&str; 4] = [
    "token_embd.",
    "position_embd.",
    "token_types.",
    "per_layer_token_embd.",
];
const TIED_SOURCE: &str = "token_embd.weight";
const OUTPUT_WEIGHT: &str = "output.weight";

/// What the load requests: layer count, offload depth and expert placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placement {
    pub n_layer: u32,
    pub n_gpu_layers: u32,
    pub moe_experts: MoeExpertPlacement,
}

/// Projected weight bytes by destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct WeightProjection {
    /// Weights resident on the GPU (upper bound).
    pub device_bytes: u64,
    /// Routed expert weights kept in host memory by the MoE override.
    pub host_expert_bytes: u64,
    /// Largest host-resident layer that op offload may stage on the GPU.
    pub staging_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Input,
    Layer(u64),
    Output,
}

fn role(name: &str) -> Role {
    if INPUT_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
        return Role::Input;
    }
    name.strip_prefix("blk.")
        .and_then(|rest| rest.split_once('.'))
        .and_then(|(index, _)| index.parse::<u64>().ok())
        .map_or(Role::Output, Role::Layer)
}

/// llama.cpp's device rule for one tensor role (see the module docs).
fn on_device(role: Role, placement: &Placement) -> bool {
    let layers = u64::from(placement.n_layer);
    let gpu_start = (layers + 1).saturating_sub(u64::from(placement.n_gpu_layers));
    match role {
        Role::Input => false,
        Role::Layer(il) if il < layers => il >= gpu_start,
        Role::Layer(_) | Role::Output => placement.n_gpu_layers >= 1,
    }
}

/// Project device/host weight bytes; `None` on arithmetic overflow.
pub(crate) fn project(tensors: &[TensorExtent], placement: &Placement) -> Option<WeightProjection> {
    let mut projection = WeightProjection::default();
    if placement.n_gpu_layers == 0 {
        return Some(projection);
    }
    let experts_on_host = placement.moe_experts == MoeExpertPlacement::Cpu;
    let mut host_layers: BTreeMap<u64, u64> = BTreeMap::new();
    for tensor in tensors {
        let role = role(&tensor.name);
        let device = on_device(role, placement);
        if device && !(experts_on_host && is_expert_tensor(&tensor.name)) {
            projection.device_bytes = projection.device_bytes.checked_add(tensor.bytes)?;
            continue;
        }
        if device {
            projection.host_expert_bytes =
                projection.host_expert_bytes.checked_add(tensor.bytes)?;
        }
        if let Role::Layer(il) = role {
            let total = host_layers.entry(il).or_insert(0);
            *total = total.checked_add(tensor.bytes)?;
        }
    }
    projection.device_bytes = projection.device_bytes.checked_add(tied_output(tensors))?;
    projection.staging_bytes = host_layers.values().copied().max().unwrap_or(0);
    Some(projection)
}

/// Bytes of the duplicated `token_embd` when the file has no output matrix.
fn tied_output(tensors: &[TensorExtent]) -> u64 {
    if tensors.iter().any(|t| t.name == OUTPUT_WEIGHT) {
        return 0;
    }
    tensors
        .iter()
        .find(|t| t.name == TIED_SOURCE)
        .map_or(0, |t| t.bytes)
}

/// Device demand of the load plus one context: weights + staging + the
/// context working-memory estimate. `None` (refuse) on overflow or an
/// unbounded context estimate.
pub(crate) fn device_demand(projection: &WeightProjection, context_bytes: usize) -> Option<usize> {
    let staging = usize::try_from(projection.staging_bytes).ok()?;
    let slot = context_with_staging(context_bytes, staging)?;
    usize::try_from(projection.device_bytes)
        .ok()?
        .checked_add(slot)
        .filter(|total| *total != usize::MAX)
}

/// Conservative allowance for each prepared context's op-offload staging.
/// Retain this per-slot, including replacement slots, not just at weight load.
pub(crate) fn context_with_staging(context_bytes: usize, staging_bytes: usize) -> Option<usize> {
    if context_bytes == 0 || context_bytes == usize::MAX {
        return None;
    }
    context_bytes
        .checked_add(staging_bytes)
        .filter(|total| *total != usize::MAX)
}

#[cfg(test)]
#[path = "offload_projection_tests.rs"]
mod tests;

#[path = "offload_layer_split.rs"]
mod split;
#[cfg(feature = "gguf")]
pub(super) use split::project_split_demand;
