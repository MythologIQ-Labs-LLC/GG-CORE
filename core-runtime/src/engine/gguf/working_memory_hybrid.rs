//! Working-memory bound for hybrid attention + recurrent + QSA models
//! (`qwen4exp`, #289 Phase 2). Unqualified: it is reached only
//! through the MoE path (`offload_moe.rs`), for any expert placement.
//!
//! Grounded in llama.cpp 1579b02 (`llama_memory_hybrid_idx`):
//! * attention KV, exact: `attn_layers * kv_size * n_head_kv * (k + v) * 2`
//!   bytes (f16), with `kv_size = n_ctx` padded to 256;
//! * QSA indexer cache, exact: K-only f16 rows of `2 * idx_dim` per cell;
//! * recurrent state, exact for `n_rs_seq = 0`: f32 conv rows
//!   `(d_conv - 1) * (d_inner + 2 * n_group * d_state)` plus f32 SSM state
//!   `d_state * d_inner` per recurrent layer, and the PLE conv window;
//! * compute and staging: no closed form exists (ggml-alloc measures it), so
//!   every large per-layer tensor of the reserve graph is *summed* rather
//!   than maxed: non-flash scores and softmax, both the fused and unfused QSA
//!   masks and pooled scores, residual streams, SSM projections, PLE rows,
//!   routed + shared experts and one micro-batch of logits;
//! * then the shared x1.125 margin, fixed overhead and the host-side kpool
//!   layout (`16 * kv_size` bytes).
//!
//! Only the f16 cache, `n_rs_seq = 0` and one sequence are modelled; any
//! other shape, or metadata `hybrid_dims` rejects, is `usize::MAX`.

use super::working_memory::{ContextShape, KvCacheKind};
pub use super::working_memory_hybrid_meta::{
    hybrid_dims, HybridDims, MetaSource, HYBRID_ARCHES, HYBRID_ARRAY_KEYS,
};

const F32: u64 = 4;
const F16: u64 = 2;
const KV_PAD: u64 = 256;
const MARGIN_NUM: u64 = 9;
const MARGIN_DEN: u64 = 8;
const OVERHEAD: u64 = 64 * 1024 * 1024;

/// Bytes one request's hybrid context can commit, or `usize::MAX`.
/// `moe_rows` are the routed + shared expert rows (`MoeShape::rows`).
pub fn hybrid_estimate(d: &HybridDims, moe_rows: u64, shape: &ContextShape) -> usize {
    let bytes = (|| {
        let dims_ok = d.kpool > 1 && d.d_conv > 1;
        if !dims_ok || shape.kv_type != KvCacheKind::F16 || shape.n_ctx == 0 || shape.n_ubatch == 0
        {
            return None;
        }
        let kv = u64::from(shape.n_ctx)
            .div_ceil(KV_PAD)
            .checked_mul(KV_PAD)?;
        let raw = caches(d, kv)?.checked_add(compute(d, moe_rows, kv, shape)?)?;
        raw.checked_mul(MARGIN_NUM)?
            .div_ceil(MARGIN_DEN)
            .checked_add(OVERHEAD)?
            .checked_add(kv.checked_mul(16)?)
    })();
    bytes
        .and_then(|b| usize::try_from(b).ok())
        .unwrap_or(usize::MAX)
}

/// Attention KV + indexer cache + recurrent state (exact upstream sizes).
pub fn caches(d: &HybridDims, kv: u64) -> Option<u64> {
    let cells = d.attn_layers.checked_mul(kv)?;
    let attn = cells
        .checked_mul(d.n_head_kv)?
        .checked_mul(d.head_k.checked_add(d.head_v)?)?
        .checked_mul(F16)?;
    let index = cells.checked_mul(d.idx_dim)?.checked_mul(2 * F16)?;
    let channels = d
        .d_inner
        .checked_add(2u64.checked_mul(d.n_group)?.checked_mul(d.d_state)?)?;
    let conv = (d.d_conv - 1).checked_mul(channels)?;
    let state = d.d_state.checked_mul(d.d_inner)?;
    let recurrent = d.n_layer.checked_sub(d.attn_layers)?;
    let rs = recurrent
        .checked_mul(conv.checked_add(state)?)?
        .checked_mul(F32)?;
    attn.checked_add(index)?
        .checked_add(rs)?
        .checked_add(ple_state(d)?)
}

fn ple_state(d: &HybridDims) -> Option<u64> {
    let Some([layers, ngram, _, conv, _]) = d.ple else {
        return Some(0);
    };
    let window = conv.checked_sub(1)?.checked_mul(ngram)?;
    layers
        .checked_mul(window)?
        .checked_mul(d.hc)?
        .checked_mul(d.n_embd)?
        .checked_mul(F32)
}

/// Upper bound on compute buffers for one micro-batch (see module docs).
fn compute(d: &HybridDims, moe_rows: u64, kv: u64, s: &ContextShape) -> Option<u64> {
    let t = u64::from(s.n_ubatch);
    let scores = t
        .checked_mul(kv)?
        .checked_mul(d.n_head)?
        .checked_mul(2 * F32)?;
    let n_pool = (kv / d.kpool + 1).div_ceil(64).checked_mul(64)?.max(64);
    let n_sel = d.top_k.checked_add(d.kpool)?;
    let masks = kv
        .checked_add(n_sel)?
        .checked_mul(t)?
        .checked_mul(4 * F32)?;
    let pooled = n_pool
        .checked_mul(t)?
        .checked_mul(d.idx_heads.checked_mul(2)?.checked_add(1)?)?;
    let gathered = d.idx_dim.checked_mul(kv)?;
    let qsa = masks
        .checked_add(pooled.checked_mul(F32)?)?
        .checked_add(gathered.checked_mul(F32)?)?
        .checked_add(kv.checked_mul(t)?.checked_mul(F32)?)?;
    let rows = token_rows(d, moe_rows)?;
    scores
        .checked_add(qsa)?
        .checked_add(t.checked_mul(rows)?.checked_mul(F32)?)
}

/// f32 elements per micro-batch token of the largest live activations.
fn token_rows(d: &HybridDims, moe_rows: u64) -> Option<u64> {
    let residual = d.hc.checked_mul(d.n_embd)?.checked_mul(4)?;
    let channels = d
        .d_inner
        .checked_add(2u64.checked_mul(d.n_group)?.checked_mul(d.d_state)?)?;
    let ssm = channels.checked_add(d.d_inner)?.checked_mul(3)?;
    let attention = d
        .n_head
        .checked_mul(d.head_k.checked_add(d.head_v)?)?
        .checked_mul(2)?;
    let indexer = d.idx_heads.checked_mul(d.idx_dim)?.checked_mul(2)?;
    let ple = match d.ple {
        Some([_, ngram, heads, _, width]) => ngram
            .checked_mul(heads)?
            .checked_mul(width)?
            .checked_mul(2)?,
        None => 0,
    };
    [
        residual,
        ssm,
        attention,
        indexer,
        ple,
        moe_rows,
        d.n_vocab,
        4 * d.dt_rank,
    ]
    .into_iter()
    .try_fold(0u64, u64::checked_add)
}

#[cfg(test)]
#[path = "working_memory_hybrid_tests.rs"]
mod tests;
