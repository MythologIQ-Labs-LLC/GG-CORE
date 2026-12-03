# V1 inference optimizations: prefix KV reuse, q8_0 KV cache, operator speculation

Status: **implemented, not yet run.** The code and tests on
`build/inference-opt` were written in build-first mode. No test suite, VM
or GPU run has happened yet, so every claim below about behavior is a
design claim until qualification evidence exists. All three features are
off by default, and the defaults leave serving behavior unchanged.

Serving-path wiring outside this branch's file lane ships as
`integrator.patch` at the repository root. Until it is applied, the
features exist only at the engine layer.

## Settings

All three use the same strict parsing as the other GGUF settings (#194): an
absent variable takes the default, and an invalid value fails the load.

| Variable | Values | Default | Notes |
|---|---|---|---|
| `GG_CORE_PREFIX_CACHE` | `off`, `on` | `off` | Takes effect only for requests that carry a reuse scope (see below). |
| `GG_CORE_KV_TYPE` | `f16`, `q8_0` | `f16` | `q8_0` is refused when `GG_CORE_FLASH_ATTN=off`. |
| `GG_CORE_SPECULATIVE` | `off`, `draft:<model_id>`, `mtp` | `off` | `mtp` parses but the load refuses it (not served by this build). |

## Per-slot prefix KV reuse

Before this change, every request reset the KV of its prepared slot. With
reuse on, a slot keeps the KV of its last *scoped* request. It also keeps a
record (`RetainedKv`) of exactly what that KV holds: the tokens, the decode
batches that produced them, the reuse scope and the model instance. The
next request with the same scope keeps the longest provably equivalent
prefix (`kv_cache_seq_rm` from the divergence point) and prefills only the
rest.

**Isolation.** Reuse is keyed by an opaque 32-byte `ReuseScope` and by the
model instance. Any mismatch fully resets the KV. A request without a
scope never reuses or keeps KV, and if it lands on a slot holding kept KV
it clears that KV first (`PreparedContext::ensure_clean`).

**Daemon scope wiring (build-first, not yet run).** The daemon derives one
scope per authenticated IPC session (`ipc/reuse_scope.rs`): SHA-256 over a
domain tag, a 32-byte per-process key from the OS CSPRNG (memory only,
never logged or persisted) and the length-prefixed session id. The
handshake token never enters the hash, and the scope never leaves the
process. The scope rides `QueuedRequest` / `StreamingQueuedRequest`
(`reuse_scope`) to `InferenceEngine::run_scoped` / `run_stream_scoped`,
which call `GgufGenerator::infer_scoped` / `generate_stream_scoped` only
when the target is a GGUF model with reuse enabled. A `None` scope, the
policy off, or any other model runs exactly the unscoped path.

- Different sessions never share KV.
- A session is bound to the connection that made the handshake, so a
  reconnect is a new session with a new scope. There is no
  cross-connection reuse, and a restart draws a new key. An
  operator-defined tenant scope would be a separate, explicit addition.
- Typed and structured requests, warmup, and embedded Rust/FFI/Python
  callers carry no scope and never reuse.
- When operator speculation is configured and eligible it runs first, and
  that request does not reuse.

**Determinism.** llama.cpp CPU logits depend on how a prompt is split into
decode batches (N7). A prefix of length `L` is reused only when all of
these hold:

- The kept batches up to `L` are identical to the first batches of the
  cold N7 plan for the new prompt.
- `L` is a cold-plan boundary.
- `L` is shorter than the prompt, so the batch that produces the logits is
  always decoded again.

The suffix is then decoded with the same batches a cold run uses.
`llama_memory_seq_rm` moves the free-cell head back, so cell placement also
matches a cold run. Generated tokens were decoded one at a time, so they
are reused only where the cold plan itself has a 1-token batch.

**Not covered.** Recurrent, hybrid and sliding-window models (any non-zero
`<arch>.attention.sliding_window`) always take the plain path. Native
evidence for the equivalence claim is still needed.

**Lease affinity.** A scoped lease prefers a slot that kept the same scope.
An unscoped lease prefers a slot with no kept KV.

Engine entry points: `GgufGenerator::generate_scoped` and
`generate_stream_scoped`. Tests:

- `prepared_context_prefix_tests.rs` (model-free)
- `prepared_context_reuse_real_tests.rs` (fixture-gated): warm output
  equals cold, a different scope never reuses, TTFT is printed
- `context_pool_prefer_tests.rs` (lease affinity)

## Optional q8_0 KV cache

`GG_CORE_KV_TYPE=q8_0` sets llama.cpp `type_k` and `type_v` to `Q8_0` (34
bytes per 32 elements instead of 64). llama.cpp needs flash attention for a
quantized V cache. It turns `Auto` on by itself and fails on `Disabled`, so
the config refuses `q8_0` together with `off`. On CPU this means q8_0 runs
llama.cpp's CPU flash-attention kernel, which is not yet qualified.

The working-memory estimate uses the q8_0 block size for the KV term. It
keeps the non-flash score bound and the x1.125 margin, and refuses a
head length that 32 does not divide (llama.cpp would reject it).

Tests: `working_memory_kv_tests.rs` and `config_gguf_opt_tests.rs`.

## Operator speculative decoding

`GG_CORE_SPECULATIVE=draft:<model_id>` turns on balanced adaptive
speculation. The named registered model drafts for every other target
(`configure_operator_speculation`).

**Entry point.** The worker's unary path (`run_controlled`) enters
`try_speculative_controlled` through `integrator.patch`.

**Fallback.** Any of these runs the plain path instead:

- the draft is fenced or missing (`try_admit_draft`)
- the request is not deterministic (temperature above 0)
- the vocabularies differ
- the request might not fit either context window
- the draft has no free slot right now

**Memory.** Unlike the library session, both models run on slots leased
from their own prepared pools. Speculation allocates nothing beyond
admitted memory and never creates a context on a request thread. The
draft lease never waits while the target lease is held.

**Output contract.** The target replays the request's own sampler chain,
including the repetition penalty, so a draft token is committed only when
the plain decoder would sample it from the same logits. Verification
batches differ from single-token decodes, so the output is expected, but
not bitwise guaranteed, to match the plain path at near-tied logits.

**Cancellation and results.** The `StopControl` is polled before every
prefill chunk and every speculative step. The request returns one terminal
result.

**Gaps:**

- Streaming is not speculated.
- `mtp` is not served. `llama_cpp_2::speculative::MtpSpeculative` exists in
  0.1.161 but owns a target context and an MTP context by value, so serving
  it needs an admitted MTP slot-pair pool.
- B-21f measured a CPU slowdown for speculation. No speedup is claimed.

Tests:

- `executor_controlled_tests.rs` (model-free contract)
- `generator_speculative_run_tests.rs` (eligibility; fixture-gated
  equivalence with the plain decoder, busy-draft fallback, stop before
  start)
- `speculative_lease_real_tests.rs` (verify/draft/rollback)
- `inference_speculative_controlled_tests.rs` (configuration, fence-miss
  fallback, real open-vs-fenced draft)
