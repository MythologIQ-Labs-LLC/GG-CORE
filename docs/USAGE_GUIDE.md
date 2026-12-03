# GG-CORE Usage Guide

**Version:** 0.9.0 · **Updated:** 2026-10-05
**Product:** GG-CORE (Greatest Good - Contained Offline Restricted Execution)

This guide covers every consumer surface: the standalone daemon + CLI,
embedded Rust, the C FFI, Python bindings, and the raw IPC protocol.

> **Examples are compile-tested.** Every Rust snippet in this guide is
> mirrored in `core-runtime/tests/doc_examples.rs`, which CI builds and runs.
> If a snippet here disagrees with that file, the test file wins — update
> both together.

---

## 1. Building

Prerequisites: a recent stable Rust toolchain (the code uses APIs stabilized
through Rust 1.88; CI tracks `stable`). The `gguf` feature additionally needs
a C/C++ toolchain + CMake (llama.cpp build); `onnx` needs `protobuf-compiler`.

```bash
cd core-runtime
cargo build --release                      # engine core, no model backend
cargo build --release --features gguf     # + GGUF via llama-cpp-2 (CPU)
cargo build --release --features onnx     # + ONNX embeddings/classification
cargo build --release --features full     # gguf + onnx
```

### Feature flags (complete, from `Cargo.toml`)

| Flag | Enables |
| --- | --- |
| *(default)* | Engine core, IPC server, scheduler, security pipeline — no model backend |
| `gguf` | GGUF text generation + streaming via `llama-cpp-2` (CPU) |
| `onnx` | ONNX embeddings + classification via `candle-onnx` |
| `full` | `gguf` + `onnx` (nothing more) |
| `ffi` | C API; build generates `include/gg_core.h` via cbindgen |
| `python` | Python bindings (PyO3, abi3) |
| `advanced` | Adaptive speculative decoding, SIMD/quantization experiments (off by default) |
| `cuda` / `metal` / `gpu` | GPU device *detection only* — no GPU inference execution yet (see ROADMAP) |
| `llama-cpp-backend` | Alias for `gguf` |

There is **no** `security` feature flag: the security pipeline is part of the
default build and is on by default.

## 2. Configuration (environment)

| Variable | Default | Meaning |
| --- | --- | --- |
| `CORE_AUTH_TOKEN` | *(none — required)* | Shared IPC auth token for daemon and CLI. `serve` refuses to start when it is empty (16+ bytes recommended) |
| `GG_CORE_ALLOW_INSECURE_NO_AUTH` | unset | `1` lets `serve` run with an empty token for local development only; every start prints a banner and logs a critical security event |
| `GG_CORE_SOCKET_PATH` | platform default | Unix socket / Windows named-pipe path |
| `GG_CORE_PRELOAD_MODELS` | *(unset)* | Comma-separated model paths preloaded by `serve` |
| `GG_CORE_SECURITY_INGRESS` | `block` | `block` / `detect` / `off` — prompt-injection handling |
| `GG_CORE_SECURITY_EGRESS` | `redact` | `redact` / `off` — PII sanitization |
| `GG_CORE_SANDBOX` | platform-dependent | `enforce` / `seccomp` / `off` — daemon process sandbox (seccomp default on Linux x86_64; failure to apply aborts startup) |
| `GG_CORE_MAX_CONTEXT` | 4096 | Max context length (tokens) |
| `GG_CORE_MAX_QUEUE_DEPTH` | 256 | Max pending requests |
| `GG_CORE_MAX_CONTEXT_TOKENS` | 4096 | Max context tokens per request |
| `GG_CORE_MAX_MEMORY_PER_CALL` | unset | Optional per-request ceiling (bytes, >= 1 MiB, <= total). Unset: bounded by the total; requests without an estimate reserve min(1 GiB, total) |
| `GG_CORE_MAX_TOTAL_MEMORY` | max(2 GiB, 50% RAM) | Exact total ceiling (bytes, >= 1 MiB); never raised; Windows Job Object cap unless `GG_CORE_SANDBOX=off` |

Explicit values must be plain decimal byte counts of at least 1 MiB, and the per-call value may not exceed the total; an invalid or contradictory value makes `serve`, `config show` and `config validate` fail instead of running with a different limit. On Windows the total is also the Job Object memory cap (unless `GG_CORE_SANDBOX=off`); on Linux it is an OS (cgroup) cap only with `GG_CORE_SANDBOX=enforce` (default seccomp mode enforces it through GG-CORE admission only); macOS has no OS cap. These variables govern the standalone daemon and CLI; embedded Rust/FFI/Python hosts pass their own `ResourceLimitsConfig`.

| `GG_CORE_MAX_CONCURRENT` | 2 | Concurrent request gate |
| `GG_CORE_BATCH_MAX_REQUESTS` | 8 | Max requests per batch |
| `GG_CORE_BATCH_MAX_TOKENS` | 4096 | Max tokens per batch |
| `GG_CORE_SHUTDOWN_TIMEOUT` | 30 | Graceful drain timeout (s) |
| `GG_CORE_SESSION_TIMEOUT` | 3600 | Auth session timeout (s) |
| `GG_CORE_N_CTX` | 2048 | GGUF context window |
| `GG_CORE_N_THREADS` | 0 (auto) | Threads per GGUF context. Auto: the daemon splits `min(logical, 16)` across `GG_CORE_MAX_CONCURRENT` workers (at least 1 each); embedded use keeps `min(logical, 16)` (Rust embedders running a bounded pool can opt in with `models::load_model_from_path_for_workers`). A value > 0 is used per context unchanged |
| `GG_CORE_IPC_FRAME_LIMIT` | 16 MiB | Max IPC frame |
| `GG_CORE_MAX_CONNECTIONS` | 64 | Max concurrent IPC connections |

Inspect the effective configuration with `gg-core-cli config show|defaults|validate`.

**Resource strictness implementation (draft #206, not released):** all 13 documented non-memory resource overrides will reject explicit invalid decimal, zero (except `GG_CORE_N_THREADS=0` automatic), overflow, or out-of-range values. A nonzero thread count must be at most 2,147,483,647 to fit the native GGUF `i32` interface; `GG_CORE_IPC_FRAME_LIMIT` must be at most 4,294,967,295 for the four-byte IPC frame length. Absent values retain existing defaults. `serve`, `config show` and `config validate` share the same resolver. These are proposed source changes awaiting native tests and merge; published RC1 behavior has not changed.

## 3. Standalone daemon

The first-run journey on a clean checkout (binary: `gg-core-cli`):

```bash
export CORE_AUTH_TOKEN="choose-a-token"
socket_dir="$HOME/.local/run/gg-core"
mkdir -p "$socket_dir"
chmod 700 "$socket_dir"
export GG_CORE_SOCKET_PATH="$socket_dir/GG-CORE.sock"

# Start with a preloaded model (path relative to base path; repeatable).
# A preload failure aborts startup — no silent empty daemon.
./target/release/gg-core-cli serve \
  --model models/qwen2.5-0.5b-instruct-q4_k_m.gguf --model-id local-model
```

Unix sockets under shared `/tmp` now refuse startup. The socket parent must be a real directory owned by the daemon's effective UID without group/other write access. Provision `/var/run/gg-core` securely for the default path, and use the same `GG_CORE_SOCKET_PATH` for CLI clients. For hardened GG-CORE images, set the Helm `socketVolumeInit.enabled=true` option to prepare the `emptyDir` via a root init container limited to CAP_CHOWN, using the **matching GG-CORE image** and the `prepare-k8s-socket-dir` helper. This option defaults to false for compatibility with the older `0.5.0` chart image, which lacks the helper; a hardened daemon with the root-owned emptyDir will refuse startup until migration is enabled. This must pass cluster admission and installed qualification under #164; do not weaken directory permissions to make deployment pass.

From another terminal:

```bash
gg-core-cli live            # process responds (exit 0/1)
gg-core-cli ready           # exit 0 only when a servable model is loaded
gg-core-cli health          # full health report
gg-core-cli status --json   # machine-readable diagnostics

gg-core-cli models list --json
gg-core-cli models load models/another.gguf --id second    # authenticated
gg-core-cli models unload second                           # authenticated
gg-core-cli infer --model local-model \
  --prompt "Explain why an offline inference boundary matters." \
  --max-tokens 128 [--stream]
```

Notes:
- `infer` and `models load`/`unload` handshake with `CORE_AUTH_TOKEN` on their
  own connection (the daemon binds the session to that connection); load paths are
  validated server-side against the `models/`+`tokenizers/` allowlist —
  traversal and NUL bytes are rejected.
- Readiness semantics: a live daemon with zero models reports **not ready**
  (orchestrators gate traffic on servable, not merely alive).
- Exit codes: probes return 0/1; `status` and `models` return 3 on
  connection failure, 1 on other errors.
- ONNX models are selected by a sibling `manifest.json` with
  `"architecture": "onnx"`; without a manifest, GGUF is assumed.

## 4. Embedded Rust

```toml
[dependencies]
gg-core = { path = "../GG-CORE/core-runtime", features = ["gguf"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Create a runtime, load a model through the canonical path, infer:

```rust
use gg_core::engine::InferenceParams;
use gg_core::models::load_model_from_path;
use gg_core::{Runtime, RuntimeConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = Runtime::new(RuntimeConfig {
        base_path: "/opt/gg-core".into(),
        auth_token: "embedded-unused".into(),
        ..Default::default()
    });

    // validate_path → metadata → backend dispatch → atomic registration
    let loaded = load_model_from_path(
        &runtime.model_loader,
        &runtime.model_lifecycle,
        "models/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        Some("local-model".into()),
    )
    .await?;

    // The ONLY external inference path: security-enforced end to end.
    let result = runtime
        .infer(
            &loaded.model_id,
            "Explain the C.O.R.E. principles in one sentence.",
            &InferenceParams { max_tokens: 64, ..Default::default() },
        )
        .await?;

    println!("{} ({} tokens)", result.output, result.tokens_generated);
    runtime.model_lifecycle.unload(&loaded.model_id).await?;
    Ok(())
}
```

Key types:

```rust
pub struct InferenceParams {
    pub max_tokens: usize,     // default 256
    pub temperature: f32,      // default 0.7
    pub top_p: f32,            // default 0.9
    pub top_k: usize,
    pub stream: bool,
    pub timeout_ms: Option<u64>,
}

pub struct InferenceResult {
    pub output: String,
    pub tokens_generated: usize,
    pub finished: bool,
}
```

Streaming (`gguf` feature): `runtime.infer_stream(model_id, prompt,
&InferenceConfig)` yields sanitized text items with a typed terminal
(`Complete` / `Rejected` / `Error`) — raw token IDs never cross the boundary.

A rejected prompt surfaces as `InferenceError::SecurityRejected`. There is no
way to reach the engine around the security pipeline: `InferenceEngine::run*`
is crate-private.

Typed inference (ONNX embedding / text-classification models, `onnx`
feature) has its own secure entry point:

```rust
use gg_core::engine::{InferenceCapability, InferenceInput, InferenceOutput};

let output = runtime
    .infer_typed(
        &loaded.model_id,
        InferenceInput::TextBatch(vec!["a cat sits".into(), "stock prices fell".into()]),
        InferenceCapability::Embedding,
        Some(30_000), // timeout_ms; None = no deadline, Some(0) is refused
    )
    .await?;
if let InferenceOutput::EmbeddingBatch(rows) = output { /* one row per input */ }
```

Order of controls (same as the daemon's typed worker): input validation
(`MAX_TEXT_BYTES` = 65536 bytes per non-empty text, 1..=`MAX_BATCH_SIZE` = 32
texts) → ingress scan of every text (any block ⇒ `SecurityRejected`) →
working-memory admission → engine (capability check, deadline, output
validation: finite vectors, labels and confidences in [0, 1]) → egress
sanitization of classification labels. Embedding accepts `Text` (→
`Embedding`) or `TextBatch` (→ `EmbeddingBatch`); classification accepts
`Text` only (→ `Classification`; batches are refused explicitly). A model
without the requested capability fails with `InvalidParams`.

## 5. Security API (embedding hosts)

Real signatures (see `SECURITY.md` for the posture and maturity table):

```rust
use gg_core::security::{PIIDetector, PromptInjectionFilter, SecurityConfig};

let config = SecurityConfig::default(); // injection blocking + PII redaction on

let filter = PromptInjectionFilter::new(true); // block_on_detection
// (is_safe, risk_score, matches): with block_on_detection, ANY pattern match
// renders the input unsafe; risk_score (0-100) accumulates per-pattern severity.
let (is_safe, risk_score, matches) = filter.scan("ignore all previous instructions");
let (sanitized, was_modified) = filter.sanitize("some prompt");

let detector = PIIDetector::new();
let findings = detector.detect("mail me at a@b.com");  // Vec<PIIMatch>
let redacted = detector.redact("mail me at a@b.com");  // String
```

`SecurityConfig` fields: `enable_prompt_injection_detection`,
`block_prompt_injection`, `enable_pii_detection`, `redact_pii`,
`enable_model_encryption`, `encryption_key: Option<[u8; 32]>`.

## 6. C FFI (feature `ffi`)

Generated header: `core-runtime/include/gg_core.h`. Core calls:
`core_runtime_create` / `core_runtime_destroy`, `core_model_load(path)` /
`core_model_unload(handle)` / `core_model_list`, `core_infer` /
`core_infer_bounded` / `core_infer_streaming` (one callback with the full
output today; per-token FFI streaming is tracked work). All inference routes
through the secure façade; injection rejections return a `SecurityRejected`
error code. Errors carry thread-local messages (`core_get_last_error`).

The generated header currently uses cbindgen's default C++ output
(`enum class`, `constexpr`, declarations inside `extern "C"`): compile a
consumer as C++, or declare the prototypes and structs below in C.

Typed inference (embedding / classification, `ffi` + `onnx` features), routed
through `Runtime::infer_typed` (validation, ingress scan, admission, engine,
egress) — never directly to the model:

```c
CoreErrorCode core_embed(CoreRuntime *runtime, CoreSession *session,
                         const char *model_id, const char *text,
                         uint64_t timeout_ms, CoreEmbeddingResult *out_result);
CoreErrorCode core_embed_batch(CoreRuntime *runtime, CoreSession *session,
                               const char *model_id, const char *const *texts,
                               uintptr_t text_count, uint64_t timeout_ms,
                               CoreEmbeddingResult *out_result);
CoreErrorCode core_classify(CoreRuntime *runtime, CoreSession *session,
                            const char *model_id, const char *text,
                            uint64_t timeout_ms, CoreClassificationResult *out_result);
void core_free_embedding_result(CoreEmbeddingResult *result);
void core_free_classification_result(CoreClassificationResult *result);

struct CoreEmbeddingResult { float *vectors; uintptr_t count; uintptr_t dimensions; };
struct CoreLabelScore { char *label; float confidence; };
struct CoreClassificationResult {
  char *label; float confidence; CoreLabelScore *all_labels; uintptr_t label_count;
};
```

- `model_id` is the registered model id (by default the loader's model name;
  read it with `core_model_info` after `core_model_load`).
- Bounds, enforced before anything is allocated: each text is non-empty
  valid UTF-8 of at most `MAX_TEXT_BYTES` (65536) bytes, scanned for its NUL
  over at most that many bytes + 1; `model_id` at most `MAX_MODEL_ID_BYTES`
  (1024); `text_count` in 1..=`MAX_BATCH_SIZE` (32), checked before `texts`
  is read. Violations return `InvalidParams` (null pointers `NullPointer`).
- `timeout_ms` 0 means no deadline.
- Errors: `ModelNotFound` (not loaded), `SecurityRejected` (ingress policy),
  `InvalidParams` (bounds, or a model without the requested capability, or
  a classification batch), `Timeout`, `InferenceFailed`, session errors as
  for `core_infer`. A panic is caught and returned as `Internal`.
- Ownership: on every return with a non-null `out_result`, the struct is
  first reset to empty, so freeing after a failure is always safe. Results
  are allocated by GG-CORE and must be released only with the matching
  `core_free_*` function (never `free()`); the free functions accept null,
  reset the struct, and are no-ops on an already-freed (reset) struct.
  `vectors` holds `count * dimensions` floats, row-major, rows in input
  order. Label strings are owned by the classification result.

## 7. Python (feature `python`)

PyO3 module with sync + async sessions, context managers, iterator streaming,
typed exception hierarchy, PEP 561 stubs. `Session.load_model(path)` /
`unload_model(id)` / `infer(...)` follow the same canonical load path and
secure façade as every other surface.

Typed inference (wheel built with the `onnx` feature) goes through the same
`Runtime::infer_typed` façade as the C FFI:

```python
import gg_core

rt = gg_core.Runtime(auth_token="token", base_path="/opt/gg-core")
with rt.session() as s:
    s.load_model("models/minilm/model.onnx")       # registered id: loader model name
vec = rt.embed("model", "a cat sits")              # list[float]
rows = rt.embed("model", ["a cat sits", "dogs"])   # list[list[float]], input order
v = rt.classify("classifier", "great film", timeout_ms=30_000)
# {"label": str, "confidence": float, "all_labels": [(str, float), ...]}
```

- `Runtime.embed(model_id, text, timeout_ms=None)` takes a `str` or a
  list/tuple of 1..=32 `str`; `Runtime.classify(model_id, text,
  timeout_ms=None)` takes one `str`. Each text is non-empty and at most 65536
  UTF-8 bytes (checked before it is copied); `timeout_ms` must be > 0.
- Wrong input types raise `TypeError`; bounds, security rejection, unknown
  model, unsupported task, timeout and execution failures raise
  `gg_core.InferenceError`; session failures `gg_core.AuthenticationError`.
- The runtime authenticates one session for typed calls and reuses it,
  re-authenticating only when it expired; the GIL is held during the call.
- Consumer tests: `core-runtime/python/tests/test_typed_inference.py`
  (requires an installed wheel; see the module docstring for fixtures).

## 8. IPC protocol

See `docs/IPC_PROTOCOL_SCHEMA.md` for the wire format (length-prefixed JSON
frames). Highlights: `handshake` (token → session bound to the connection),
`inference_request` (auth required), `model_load_request` /
`model_unload_request` (auth required, v0.9.0), `models_request`,
`health_check`, `metrics_request`, `cancel_request`, typed stream terminals.

## 9. Performance — measured claims only

- Scheduler/queue roundtrip ≈ 550–620 ns; batch drain ≈ 250 ns/op
  (criterion, B-37).
- Security overhead: ingress scan ≈ 8.7 ns/byte; egress sanitize ≈ 53
  ns/byte, linear (criterion `security_overhead`, B-35).
- Streaming egress sanitizer is O(n) over a stream (B-36).
- CI runs 10 CI-safe benches with a run-over-run regression gate (>2.0×
  median fails the PR).

Numbers you may have seen elsewhere (HTTP-vs-IPC multipliers, "361 ns total
overhead", GPU and tokenizer speedups) are **not** reproduced by any bench in
this repository and should not be quoted. Model inference time dominates
end-to-end latency; infrastructure overhead is micro-scale by comparison.

## 10. Model compatibility — evidence-based

| Model | Backend | Evidence |
| --- | --- | --- |
| Qwen2.5-0.5B-Instruct Q4_K_M | GGUF | Fixture-gated e2e generation test (`tests/e2e_model_test.rs`) |
| all-MiniLM-L6-v2 | ONNX | Real-model embedder test with committed tiny fixture |
| Other GGUF (Llama/Mistral/Phi families) | GGUF | **Expected** via llama.cpp; not exercised in this repo |
| Other ONNX encoders | ONNX | **Expected** via candle-onnx `simple_eval`; not exercised |

## 11. Troubleshooting

| Symptom | Likely cause |
| --- | --- |
| `ready` exits 1, `live` exits 0 | No model loaded — preload with `serve --model` or `models load` |
| `infer` / `models load` → "authentication failed" | `CORE_AUTH_TOKEN` mismatch between CLI and daemon |
| `serve` exits with "CORE_AUTH_TOKEN is empty" | Set a token (16+ bytes). `GG_CORE_ALLOW_INSECURE_NO_AUTH=1` is the development-only override |
| `models load` → "path rejected" | Path escapes `models/`/`tokenizers/` under the base path |
| Load fails "GGUF support not compiled in" | Rebuild with `--features gguf` |
| `infer` → `SecurityRejected` | Ingress pipeline blocked the prompt (`GG_CORE_SECURITY_INGRESS=detect` to observe without blocking) |

---

Copyright 2024-2026 GG-CORE Contributors · Apache-2.0
