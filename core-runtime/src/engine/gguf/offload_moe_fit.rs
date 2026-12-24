//! Which expert split would have fitted, for the text of a refusal.
//!
//! Advisory only: it never changes the configuration or retries, and it
//! covers the weights plus one context at a single free-memory reading.

use super::gguf_dir::TensorExtent;
use super::{block_index, device_demand, is_expert_tensor, project, MoeExpertPlacement, Placement};
use crate::engine::gguf::offload_moe_policy::MAX_CPU_BLOCKS;

/// Whether the file holds any routed expert tensor.
pub(crate) fn has_experts(tensors: &[TensorExtent]) -> bool {
    tensors.iter().any(|t| is_expert_tensor(&t.name))
}

/// The placement keeping the fewest expert blocks in host memory that `fits`.
/// Blocks past `n_layer` (MTP) count too; `cpu` is tried last.
pub(crate) fn smallest_fit(
    tensors: &[TensorExtent],
    placement: &Placement,
    context_bytes: usize,
    fits: impl Fn(usize) -> bool,
) -> Option<MoeExpertPlacement> {
    let last = tensors
        .iter()
        .filter(|t| is_expert_tensor(&t.name))
        .filter_map(|t| block_index(&t.name))
        .max()?;
    let blocks = u32::try_from(last).ok()?.min(MAX_CPU_BLOCKS);
    (1..=blocks)
        .map(MoeExpertPlacement::CpuBlocks)
        .chain([MoeExpertPlacement::Cpu])
        .find(|&moe_experts| {
            let candidate = Placement {
                moe_experts,
                ..*placement
            };
            project(tensors, &candidate)
                .filter(|p| p.host_expert_bytes > 0)
                .and_then(|p| device_demand(&p, context_bytes))
                .is_some_and(&fits)
        })
}

/// Text appended to a refusal; empty for a model without routed experts.
pub(crate) fn hint(
    tensors: &[TensorExtent],
    placement: &Placement,
    context_bytes: usize,
    fits: impl Fn(usize) -> bool,
) -> String {
    if !has_experts(tensors) {
        return String::new();
    }
    match smallest_fit(tensors, placement, context_bytes, fits) {
        Some(split) => format!(
            "; at this reading GG_CORE_MOE_EXPERTS={split} would fit the weights plus one context \
             (GG_CORE_MAX_CONCURRENT contexts are checked separately)"
        ),
        None => "; no expert split fits at this reading".into(),
    }
}

#[cfg(test)]
mod tests {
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
        smallest_fit(tensors, placement, 1, |need| need <= room).map(|p| p.to_string())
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
        let yes = hint(&tensors, &all_layers(), 1, |need| need <= 336);
        assert!(yes.contains("GG_CORE_MOE_EXPERTS=cpu:1 "), "{yes}");
        assert!(yes.contains("GG_CORE_MAX_CONCURRENT"), "{yes}");
        let no = hint(&tensors, &all_layers(), 1, |_| false);
        assert!(no.contains("no expert split fits"), "{no}");
        let dense = [t("blk.0.attn_q.weight", 10)];
        assert_eq!(hint(&dense, &all_layers(), 1, |_| false), "");
    }
}
