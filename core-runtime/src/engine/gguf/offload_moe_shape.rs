//! Expert counts and widths for the MoE bound (sidecar of `offload_moe.rs`).

/// Expert counts and widths read from GGUF metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::engine::gguf) struct MoeShape {
    pub n_expert: u64,
    pub n_used: u64,
    pub n_ff_exp: u64,
    pub n_ff_shexp: u64,
    pub n_shared: u64,
}

impl MoeShape {
    /// Whether shared-expert rows are stated and therefore counted.
    pub(in crate::engine::gguf) fn has_shared(&self) -> bool {
        self.n_shared > 0 && self.n_ff_shexp > 0
    }

    /// Extra activation rows per micro-batch token (see the module docs).
    pub(in crate::engine::gguf) fn rows(&self, n_embd: u64) -> Option<u64> {
        let routed = self.n_used.checked_mul(self.n_ff_exp)?.checked_mul(3)?;
        let outputs = self.n_used.checked_mul(n_embd)?;
        let shared = self.n_shared.checked_mul(self.n_ff_shexp)?.checked_mul(3)?;
        routed
            .checked_add(outputs)?
            .checked_add(self.n_expert)?
            .checked_add(shared)
    }
}

/// Validate scalar expert metadata: `1 <= used <= experts`, nonzero widths.
pub(in crate::engine::gguf) fn moe_shape(scalar: impl Fn(&str) -> Option<u64>) -> Option<MoeShape> {
    let n_expert = scalar("expert_count").filter(|n| *n > 0)?;
    let n_used = scalar("expert_used_count").filter(|n| (1..=n_expert).contains(n))?;
    let n_ff_exp = scalar("expert_feed_forward_length")
        .or_else(|| scalar("feed_forward_length"))
        .filter(|n| *n > 0)?;
    let n_ff_shexp = scalar("expert_shared_feed_forward_length").unwrap_or(0);
    let n_shared = scalar("expert_shared_count").unwrap_or(u64::from(n_ff_shexp > 0));
    Some(MoeShape {
        n_expert,
        n_used,
        n_ff_exp,
        n_ff_shexp,
        n_shared,
    })
}
