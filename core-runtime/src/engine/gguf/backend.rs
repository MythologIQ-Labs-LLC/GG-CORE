//! llama-cpp-2 backend for GGUF inference.
//!
//! Model loading, tokenization and context creation via the llama-cpp-2
//! Rust bindings. Request execution on a prepared context lives in
//! `execute.rs`; speculative helpers in `backend_speculative.rs`.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;

use crate::engine::{InferenceConfig, InferenceError};

use super::prefill::{decode_prompt, PrefillShape, StopCheck};

thread_local! {
    /// llama contexts created *on this thread* (plan v4 I1): a request runs
    /// on one thread, so tests prove no request thread creates a context
    /// without interference from parallel tests.
    static CONTEXTS_CREATED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Contexts created so far on the calling thread.
pub fn contexts_created_here() -> u64 {
    CONTEXTS_CREATED_HERE.with(std::cell::Cell::get)
}

/// Holds the loaded llama-cpp-2 model and a handle to the process backend.
pub struct LlamaBackendInner {
    backend: &'static LlamaBackend,
    pub(super) model: LlamaModel,
    pub(super) shape: super::working_memory::ContextShape,
    working_bytes: usize,
    pub(super) n_threads: i32,
}

// SAFETY: LlamaModel and LlamaBackend are Send+Sync in llama-cpp-2.
unsafe impl Send for LlamaBackendInner {}
unsafe impl Sync for LlamaBackendInner {}

/// The process-wide llama.cpp backend.
///
/// llama-cpp-2 permits exactly one live `LlamaBackend` and frees it on drop.
/// Tying it to a model's lifetime made `unload` + `load` fail with
/// `BackendAlreadyInitialized` whenever any generation thread still held the
/// old model (for example right after a cancelled or expired stream, while the
/// native loop winds down to its next checkpoint). Initialize once and keep it
/// for the life of the process; model lifetimes then never depend on each
/// other's in-flight work.
fn process_backend() -> Result<&'static LlamaBackend, InferenceError> {
    static BACKEND: OnceLock<LlamaBackend> = OnceLock::new();
    static INIT: Mutex<()> = Mutex::new(());
    if let Some(backend) = BACKEND.get() {
        return Ok(backend);
    }
    let _serialize = INIT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(backend) = BACKEND.get() {
        return Ok(backend);
    }
    let backend = LlamaBackend::init()
        .map_err(|e| InferenceError::ModelError(format!("backend init: {e}")))?;
    Ok(BACKEND.get_or_init(|| backend))
}

impl LlamaBackendInner {
    /// Load a GGUF model from disk.
    pub fn load(path: &Path, config: &super::GgufConfig) -> Result<Self, InferenceError> {
        let backend = process_backend()?;
        let model_params = LlamaModelParams::default().with_n_gpu_layers(config.n_gpu_layers);
        let model = LlamaModel::load_from_file(backend, path, &model_params)
            .map_err(|e| InferenceError::ModelError(format!("load: {e}")))?;
        let (shape, working_bytes) = super::working_memory::shape_for(&model, config.n_ctx);
        let n_threads = resolve_threads(config.n_threads);
        Ok(Self {
            backend,
            model,
            shape,
            working_bytes,
            n_threads,
        })
    }

    /// Bytes one request's context can commit (admitted before llama.cpp).
    pub fn working_memory_estimate(&self) -> usize {
        self.working_bytes
    }

    pub fn model_size(&self) -> usize {
        self.model.size() as usize
    }

    /// Get EOS token ID.
    pub fn eos_token(&self) -> Option<u32> {
        Some(self.model.vocab().eos().0 as u32)
    }

    /// Tokenize a prompt string (adds BOS; parses special tokens, matching
    /// the pre-0.1.158 `str_to_token(_, AddBos::Always)` behavior).
    pub fn tokenize(&self, text: &str) -> Result<Vec<LlamaToken>, InferenceError> {
        Ok(self.model.vocab().tokenize(text.as_bytes(), true, true))
    }

    /// Convert token IDs back to a string (lossy UTF-8, so multi-byte
    /// characters split across token boundaries decode correctly).
    pub fn detokenize(&self, tokens: &[LlamaToken]) -> Result<String, InferenceError> {
        let vocab = self.model.vocab();
        let mut bytes = Vec::new();
        for &t in tokens {
            bytes.extend_from_slice(&vocab.token_to_piece(t, false, None));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Plain prompt prefill on the deterministic schedule, stop or no stop
    /// (`prefill_schedule`): the split depends only on this model, the
    /// thread bucket and the prompt.
    pub(super) fn prefill(
        &self,
        ctx: &mut LlamaContext<'_>,
        tokens: &[LlamaToken],
        should_stop: StopCheck<'_>,
    ) -> Result<bool, InferenceError> {
        decode_prompt(ctx, tokens, self.prefill_shape(), should_stop)
    }

    /// What this backend's prefill schedule depends on.
    pub(super) fn prefill_shape(&self) -> PrefillShape {
        PrefillShape {
            threads: u32::try_from(self.n_threads).unwrap_or(1),
            model_bytes: self.model.size(),
        }
    }

    /// Create a llama context (uninterruptible `sched_reserve`, ~1-4 s).
    /// Production calls this only while preparing a model or on the
    /// refiller thread, never on a request path (plan v4 I1).
    pub(super) fn create_context(&self) -> Result<LlamaContext<'_>, InferenceError> {
        let params = self.shape.params(self.n_threads);
        if params.n_seq_max() != 1 {
            return Err(InferenceError::ModelError(
                "prepared contexts require exactly one sequence".into(),
            ));
        }
        CONTEXTS_CREATED_HERE.with(|c| c.set(c.get() + 1));
        self.model
            .new_context(self.backend, params)
            .map_err(|e| InferenceError::ModelError(format!("ctx: {e}")))
    }

    /// What a context created now is bound to (plan v4 §2, condition F).
    pub(super) fn binding(&self) -> super::prepared_context::Binding {
        super::prepared_context::Binding {
            instance: self as *const Self as usize,
            n_ctx: self.shape.n_ctx,
            n_threads: self.n_threads,
            n_seq_max: self.shape.params(self.n_threads).n_seq_max(),
        }
    }
}

pub(super) fn ensure_prompt_room(
    ctx: &LlamaContext<'_>,
    prompt_len: usize,
) -> Result<(), InferenceError> {
    if prompt_len == 0 {
        return Err(InferenceError::InputValidation(
            "prompt must contain at least one token".into(),
        ));
    }
    if prompt_len >= ctx.n_ctx() as usize {
        return Err(InferenceError::InputValidation(format!(
            "prompt contains {prompt_len} tokens, leaving no room in the {}-token context",
            ctx.n_ctx()
        )));
    }
    Ok(())
}

pub(super) fn add_one(
    batch: &mut LlamaBatch,
    tok: LlamaToken,
    pos: i32,
) -> Result<(), InferenceError> {
    batch
        .add(tok, pos, &[0], true)
        .map_err(|e| InferenceError::ModelError(format!("batch: {e}")))
}

pub(super) fn decode(
    ctx: &mut LlamaContext<'_>,
    batch: &mut LlamaBatch,
) -> Result<(), InferenceError> {
    super::stop_observe::timed_decode(ctx, batch)
}

pub(super) fn build_sampler(config: &InferenceConfig, n_vocab: i32) -> LlamaSampler {
    let mut s = Vec::new();
    if config.repetition_penalty > 1.0 {
        s.push(LlamaSampler::penalties(
            n_vocab,
            64,
            config.repetition_penalty,
            0.0,
            0.0,
        ));
    }
    if config.top_k > 0 {
        s.push(LlamaSampler::top_k(config.top_k as i32));
    }
    s.push(LlamaSampler::top_p(config.top_p, 1));
    s.push(LlamaSampler::temp(config.temperature));
    s.push(LlamaSampler::dist(42));
    LlamaSampler::chain_simple(s)
}

/// `GgufConfig::n_threads` (0 = auto for one worker; the daemon dispatch path
/// resolves its divided value before load) through the single thread policy.
fn resolve_threads(n: u32) -> i32 {
    i32::try_from(super::threads::per_context_for_host(n, 1)).unwrap_or(4)
}

#[cfg(test)]
#[path = "backend_real_tests.rs"]
mod real_model_regression_tests;

#[cfg(test)]
#[path = "backend_test_api.rs"]
mod test_api;

#[cfg(test)]
#[path = "backend_lifetime_tests.rs"]
mod lifetime_tests;

#[cfg(test)]
#[path = "backend_cancel_tests.rs"]
mod cancel_tests;

#[cfg(test)]
#[path = "backend_cancel_latency_tests.rs"]
mod cancel_latency_tests;

#[cfg(test)]
#[path = "prefill_cross_model_tests.rs"]
mod cross_model_tests;
