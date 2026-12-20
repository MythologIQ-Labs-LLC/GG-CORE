//! #335 isolated build experiment. Never discount admission for reduced SWA.
//! Set GG_CORE_GLIMMER_SWA=reduced at compile time in a separate target dir.
//! The build-time setting cannot change between initial preparation and refill.
use super::super::working_memory::{model_dims, ContextShape, KvCacheKind, ModelDims, N_UBATCH};
use super::{InferenceError, LlamaBackendInner, LlamaContext, LlamaModel, CONTEXTS_CREATED_HERE};

fn policy(value: Option<&str>) -> Result<bool, InferenceError> {
    match value {
        None | Some("full") => Ok(false),
        Some("reduced") => Ok(true),
        _ => Err(InferenceError::ModelError(
            "invalid build setting GG_CORE_GLIMMER_SWA (use full or reduced)".into(),
        )),
    }
}

pub(super) fn requested() -> Result<bool, InferenceError> {
    policy(option_env!("GG_CORE_GLIMMER_SWA"))
}

fn supported(d: &ModelDims, s: &ContextShape, arch: &str, window: &str) -> bool {
    arch == "muse-glimmer"
        && window == "2048"
        && !d.unsupported
        && d.n_layer == 52
        && d.n_embd == 6656
        && d.n_ff == Some(19968)
        && d.n_head == 32
        && d.n_head_kv == 2
        && d.head_k == Some(128)
        && d.head_v == Some(128)
        && s.n_ubatch == N_UBATCH
        && matches!(s.n_ctx, 8192 | 16384 | 32768)
        && s.kv_type == KvCacheKind::F16
        && !s.prefix_cache
}

fn validate(model: &LlamaModel, shape: &ContextShape) -> Result<(), InferenceError> {
    let arch = model
        .meta_val_str("general.architecture")
        .unwrap_or_default();
    let window = model
        .meta_val_str("muse-glimmer.attention.sliding_window")
        .unwrap_or_default();
    if !supported(&model_dims(model), shape, &arch, &window) {
        return Err(InferenceError::ModelError(
            "reduced SWA requires Glimmer 30B, F16 KV, 8/16/32K and prefix cache off".into(),
        ));
    }
    Ok(())
}

impl LlamaBackendInner {
    pub(super) fn create_context_with_swa(
        &self,
        reduced: bool,
    ) -> Result<LlamaContext<'_>, InferenceError> {
        let params = self.shape.params(self.n_threads);
        let params = if reduced {
            validate(&self.model, &self.shape)?;
            params.with_swa_full(false)
        } else {
            params
        };
        if params.n_seq_max() != 1 {
            return Err(InferenceError::ModelError(
                "prepared contexts require exactly one sequence".into(),
            ));
        }
        let _gpu_admission = super::super::offload::admit_context(
            &self.shape,
            self.working_bytes,
            self.gpu_binding.as_ref(),
        )?;
        CONTEXTS_CREATED_HERE.with(|c| c.set(c.get() + 1));
        self.model
            .new_context(self.backend, params)
            .map_err(|e| InferenceError::ModelError(format!("ctx: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::gguf::GgufConfig;
    use llama_cpp_2::llama_batch::LlamaBatch;
    use llama_cpp_2::token::LlamaToken;
    use std::io::Read;

    #[test]
    fn glimmer_swa_policy() {
        assert!(!policy(None).unwrap());
        assert!(!policy(Some("full")).unwrap());
        assert!(policy(Some("unknown")).is_err());
        assert!(policy(Some("reduced")).unwrap());
        let mut s = ContextShape::new(8192);
        let mut d = ModelDims {
            n_layer: 52,
            n_embd: 6656,
            n_ff: Some(19968),
            n_head: 32,
            n_head_kv: 2,
            head_k: Some(128),
            head_v: Some(128),
            n_vocab: 202048,
            unsupported: false,
        };
        let ok = |d: &ModelDims, s: &ContextShape| supported(d, s, "muse-glimmer", "2048");
        assert!(ok(&d, &s));
        assert!(!supported(&d, &s, "qwen4exp", "2048"));
        assert!(!supported(&d, &s, "muse-glimmer", ""));
        assert!(s.params(1).swa_full());
        assert!(!s.params(1).with_swa_full(false).swa_full());
        s.prefix_cache = true;
        assert!(!ok(&d, &s));
        s.prefix_cache = false;
        d.head_k = None;
        assert!(!ok(&d, &s));
    }

    const PINNED_SHA256: &str = "46f1b94507d91fe7ffe943504e99e6c82dd763ba7cb380de85d9f6cbca16719a";

    fn sha256_file(path: &std::path::Path) -> String {
        use sha2::{Digest, Sha256};
        let mut file = std::fs::File::open(path).unwrap();
        let mut hash = Sha256::new();
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = file.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        hex::encode(hash.finalize())
    }

    fn argmax_finite(logits: &[f32]) -> usize {
        assert!(!logits.is_empty() && logits.iter().all(|v| v.is_finite()));
        logits
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0
    }

    /// 16 raw greedy IDs after `tokens[..n]`; the selected mode uses the
    /// production `create_context` path, the other mode is the control.
    fn greedy(b: &LlamaBackendInner, tokens: &[LlamaToken], n: usize, reduced: bool) -> Vec<usize> {
        let mut ctx = if reduced == requested().unwrap() {
            b.create_context().unwrap()
        } else {
            b.create_context_with_swa(reduced).unwrap()
        };
        assert!(b.prefill(&mut ctx, &tokens[..n], None).unwrap());
        let mut ids = Vec::new();
        for pos in n..n + 16 {
            ids.push(argmax_finite(ctx.get_logits()));
            if ids.len() == 16 {
                break;
            }
            let mut batch = LlamaBatch::new(1, 1);
            let token = LlamaToken(i32::try_from(ids[ids.len() - 1]).unwrap());
            super::super::add_one(&mut batch, token, i32::try_from(pos).unwrap()).unwrap();
            super::super::decode(&mut ctx, &mut batch).unwrap();
        }
        ids
    }

    fn station_prompt() -> String {
        use std::fmt::Write;
        let mut prompt = String::new();
        for i in 0..1500 {
            writeln!(prompt, "Station {i}: beacon interval {}.", (i * 37) % 251).unwrap();
        }
        prompt
    }

    #[test]
    #[ignore = "requires pinned Q4_K_M artifact and an isolated CPU host"]
    fn glimmer_swa_native() {
        let path = std::env::var_os("GG_CORE_GLIMMER_MODEL").expect("set GG_CORE_GLIMMER_MODEL");
        let path = std::path::Path::new(&path);
        assert_eq!(sha256_file(path), PINNED_SHA256);
        let config = GgufConfig {
            n_ctx: 8192,
            n_gpu_layers: 0,
            n_threads: 4,
            n_contexts: 1,
            ..Default::default()
        };
        let backend = LlamaBackendInner::load(path, &config).unwrap();
        validate(&backend.model, &backend.shape).unwrap();
        let tokens = backend.tokenize(&station_prompt()).unwrap();
        assert!(tokens.len() >= 6144);
        let selected = requested().unwrap();
        for n in [2047, 2048, 2049, 2559, 2560, 2561, 6144] {
            let full = greedy(&backend, &tokens, n, false);
            assert_eq!(
                full,
                greedy(&backend, &tokens, n, true),
                "greedy mismatch at {n}"
            );
            eprintln!("GG335 prompt={n} matched=16 reduced_build={selected}");
        }
    }
}
