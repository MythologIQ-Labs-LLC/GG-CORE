//! Validated `qwen4exp` metadata for the hybrid working-memory bound
//! (sidecar of `working_memory_hybrid.rs`). Every rule mirrors the checks in
//! llama.cpp 1579b02 `models/qwen4exp.cpp` load_hparams, so a model llama.cpp
//! would reject, or one this reader cannot read exactly, has no dims.

/// Architectures whose memory layout the hybrid bound models.
pub const HYBRID_ARCHES: [&str; 1] = ["qwen4exp"];

/// Array keys (under `{arch}.`) the bound reads. llama.cpp exposes no array
/// metadata through `meta_val_str`, so callers read these from the file.
pub const HYBRID_ARRAY_KEYS: [&str; 3] = [
    "attention.compress_ratios",
    "attention.recurrent_layers",
    "ple.layers",
];

/// Dimensions of a hybrid attention + recurrent + QSA-indexer model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridDims {
    /// Trunk layers (`block_count - nextn_predict_layers`).
    pub n_layer: u64,
    pub n_embd: u64,
    pub n_head: u64,
    pub n_head_kv: u64,
    pub head_k: u64,
    pub head_v: u64,
    pub n_vocab: u64,
    /// Trunk layers that are attention (not recurrent).
    pub attn_layers: u64,
    pub d_conv: u64,
    pub d_inner: u64,
    pub d_state: u64,
    pub n_group: u64,
    pub dt_rank: u64,
    pub hc: u64,
    pub idx_heads: u64,
    pub idx_dim: u64,
    pub top_k: u64,
    pub kpool: u64,
    /// Per-layer-embedding window: (layers, ngram, heads, conv, width).
    pub ple: Option<[u64; 5]>,
}

/// `{arch}.{key}` lookup over llama.cpp's metadata strings.
pub trait MetaSource {
    fn raw(&self, key: &str) -> Option<String>;

    fn scalar(&self, key: &str) -> Option<u64> {
        self.raw(key)?.trim().parse().ok()
    }

    fn nonzero(&self, key: &str) -> Option<u64> {
        self.scalar(key).filter(|v| *v > 0)
    }

    /// Elements of an array value (`[a, b, ...]`), or `None`.
    fn array(&self, key: &str) -> Option<Vec<String>> {
        let text = self.raw(key)?;
        let body = text.trim().strip_prefix('[')?.strip_suffix(']')?;
        Some(body.split(',').map(|v| v.trim().to_owned()).collect())
    }
}

impl<F: Fn(&str) -> Option<String>> MetaSource for F {
    fn raw(&self, key: &str) -> Option<String> {
        self(key)
    }
}

/// Read and validate the dims, or `None` when any rule fails.
pub fn hybrid_dims(meta: &impl MetaSource, n_vocab: u64) -> Option<HybridDims> {
    let n_all = meta.nonzero("block_count")?;
    let n_layer = n_all.checked_sub(meta.scalar("nextn_predict_layers").unwrap_or(0))?;
    let n_head = meta.nonzero("attention.head_count")?;
    let n_head_kv = meta
        .nonzero("attention.head_count_kv")
        .filter(|kv| *kv <= n_head)?;
    let (top_k, kpool) = qsa(meta)?;
    Some(HybridDims {
        n_layer: Some(n_layer).filter(|n| *n > 0)?,
        n_embd: meta.nonzero("embedding_length")?,
        n_head,
        n_head_kv,
        head_k: meta.nonzero("attention.key_length")?,
        head_v: meta.nonzero("attention.value_length")?,
        n_vocab: Some(n_vocab).filter(|n| *n > 0)?,
        attn_layers: attention_layers(meta, n_all, n_layer)?,
        d_conv: meta.scalar("ssm.conv_kernel").filter(|v| *v > 1)?,
        d_inner: meta.nonzero("ssm.inner_size")?,
        d_state: meta.nonzero("ssm.state_size")?,
        n_group: meta.nonzero("ssm.group_count")?,
        dt_rank: meta.nonzero("ssm.time_step_rank")?,
        hc: meta.scalar("hyper_connection.count").filter(|v| *v > 1)?,
        idx_heads: meta.nonzero("attention.indexer.head_count")?,
        idx_dim: meta.nonzero("attention.indexer.key_length")?,
        top_k,
        kpool,
        ple: ple(meta)?,
    })
}

/// Trunk attention layers from `attention.recurrent_layers`, or from
/// `full_attention_interval` (default 4) when the array is absent.
fn attention_layers(meta: &impl MetaSource, n_all: u64, n_layer: u64) -> Option<u64> {
    if meta.raw("attention.recurrent_layers").is_none() {
        let interval = meta.scalar("full_attention_interval").unwrap_or(4);
        return (interval > 0).then(|| n_layer / interval);
    }
    let flags = meta.array("attention.recurrent_layers")?;
    if u64::try_from(flags.len()).ok()? != n_all {
        return None;
    }
    let trunk = usize::try_from(n_layer).ok()?;
    let mut attention = 0;
    for flag in &flags[..trunk] {
        match flag.as_str() {
            "false" => attention += 1,
            "true" => {}
            _ => return None,
        }
    }
    Some(attention)
}

/// `(top_k, kpool)`: every nonzero compress ratio equal, > 1, dividing top_k.
fn qsa(meta: &impl MetaSource) -> Option<(u64, u64)> {
    let top_k = meta.nonzero("attention.indexer.top_k")?;
    let ratios = match meta.array("attention.compress_ratios") {
        Some(values) => values,
        None => vec![meta.raw("attention.compress_ratios")?],
    };
    let parsed: Option<Vec<u64>> = ratios.iter().map(|v| v.parse().ok()).collect();
    let mut nonzero = parsed?.into_iter().filter(|v| *v > 0);
    let kpool = nonzero.next()?;
    let consistent = nonzero.all(|v| v == kpool);
    (consistent && kpool > 1 && top_k.is_multiple_of(kpool)).then_some((top_k, kpool))
}

/// Optional per-layer-embedding window; at most one PLE layer upstream.
fn ple(meta: &impl MetaSource) -> Option<Option<[u64; 5]>> {
    let Some(layers) = meta.array("ple.layers") else {
        return meta.raw("ple.layers").is_none().then_some(None);
    };
    if layers.len() != 1 {
        return None;
    }
    let window = [
        1,
        meta.nonzero("ple.ngram_size")?,
        meta.nonzero("ple.heads_per_ngram")?,
        meta.nonzero("ple.conv_kernel")?,
        meta.nonzero("embedding_length_per_layer_input")?,
    ];
    Some(Some(window))
}
