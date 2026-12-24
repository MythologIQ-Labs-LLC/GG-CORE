# GGUF worker context reuse (#226 N7 R5 remedy)

Status: PLAN **v4**. v2 answered the v1 audit VETO (findings 1–18). The v3 amendments
answer the v2 VETO (A–C, D–J). The v4 amendments answer the v3 VETO (K1, K2, G).

Owner decision, 2026-11-29: take option 1 (reusable per-worker GGUF contexts) and keep the
N7 R5 and R6 thresholds unchanged.

Risk grade: **L3**. The change touches memory admission, tenant isolation and the
native-execution lifetime.

## Problem

At `f6170bc`, every GGUF request calls `LlamaBackendInner::create_context()`. That call
runs llama.cpp `sched_reserve`, which takes about 1.2 s (median) and up to 3.6 s and cannot
be interrupted. `setup_stop` is checked only *before* the call and again at the first
prefill chunk, so a cancel that arrives during the reserve waits for all of it. N7 R5
failed 51/54 at `f6170bc` for this reason.

## Goal and non-goals

**Goal:** no **non-speculative** GGUF request path creates a llama context. This covers
daemon unary, daemon streaming, embedded Rust/FFI/Python unary, and embedded streaming.
- Each model instance prepares a fixed pool of contexts at load: after their memory has
  been reserved, and before the instance is registered.
- A request leases one context exclusively.
- After a verified reset, the context returns to the pool.
- A context that cannot be verified is discarded. It is replaced off the request path.

**Non-goals:**
- No change to N7 thresholds, harness or acceptance.
- No change to speculative execution (§8).
- No GPU, partitioning or VM change.
- No KV content sharing between requests. Only the allocation is reused, never its content.

## Must-hold invariants

| ID | Invariant |
|---|---|
| I1 | No `create_context` on any request thread on a non-speculative path. A test-visible counter checks this. |
| I2 | Contexts are reserved against the budget **before** llama.cpp allocates them, on every load path. |
| I3 | Every request starts from an empty, verified KV (seq 0, with `n_seq_max == 1` asserted). It gets a fresh sampler chain. Any doubt means discard. |
| I4 | A lease never blocks on another request's reset: the reset runs outside the pool lock. Waiting for a lease is cooperative and cancel-aware. |
| I5 | Resident budget is credited only after every context and the weights are freed (existing `Resident` release ordering). |
| I6 | The per-call ceiling (`GG_CORE_MAX_MEMORY_PER_CALL`) and the `UNBOUNDED` refusal behave as today. |
| I7 | N7 R7 still holds: one output hash per configuration. A reused context must reproduce a fresh context's output. |

## Design

### 0. Features and dependencies (finding 1)

- `gguf = ["llama-cpp-2", "dep:self_cell"]`. `advanced` keeps `dep:self_cell`.
- `self_cell 1.3.0` is already in `Cargo.lock` (used today under `advanced`), so there is
  **no lockfile change** and no new crate for cargo-deny.
- The default feature set (`default = []`) does not include `gguf` and is unaffected.
- Qualification runs fmt, clippy and tests for default, gguf, advanced, onnx and python, as
  today.

### 1. Slot pool: `engine/gguf/context_pool.rs` (new, generic, no native code)

```text
trait Reusable: Send { fn reset(&mut self) -> Result<(), String>; }
struct SlotPool<C> { state: Mutex<PoolState<C>>, ready: Condvar, capacity: usize }
struct PoolState<C> { slots: Vec<Option<C>>, live: usize, refilling: usize }
fn lease(&self, stop: StopCheck, max_wait: Duration) -> Result<Lease<'_, C>, PoolError>
```

- **Locking:**
  - The lock is held only to take or put back an `Option<C>`.
  - It is poison-tolerant (`unwrap_or_else(into_inner)`).
  - No panic can escape `Drop`.
- **`lease()`:**
  - takes the first present slot;
  - otherwise waits on the condvar in steps of at most 1 ms and checks `stop` at every step;
  - is never woken late by a reset, because resets happen outside the lock.
  - It returns:
    - `Stopped` when the request is cancelled or past its deadline (the S3 trace records
      phase `setup` with no decode);
    - `Exhausted` when `max_wait` elapses (explicit, retryable);
    - `Unavailable` at once when `live == 0` and `refilling == 0`.
  - It **never creates** a context.
- **`Lease` drop**, outside the lock:
  1. If the thread is panicking, or the lease was `taint()`ed, **discard** the context.
     A taint follows a native decode or batch error, because its KV state is unknown.
  2. Otherwise call `reset()`. If it errors, **discard**.
  3. Otherwise lock, put the context back into its own slot index, and notify.
- **On a discard:**
  - `live -= 1` and `refilling += 1`;
  - a refill request goes to the pool's refiller (§3);
  - a `warn` is logged on target `gg_core::context_pool` with the slot index and reason.
- **`prepare(n, make)`:**
  - fills the slots exactly once; a second call is an error;
  - a creation failure drops every context made so far and returns the error;
  - `status() -> PoolStatus { capacity, live, refilling, discards }` is public for health
    reporting.

### 2. Prepared context: `engine/gguf/prepared_context.rs` (new)

- **Ownership:** `self_cell` owns `Arc<LlamaBackendInner>` plus the dependent
  `LlamaContext<'_>`.
  - Send is derived automatically. No `unsafe impl` is added, and Sync is not needed
    because the pool is behind a `Mutex`.
  - The dependent drops before the owner.
- **Binding** `{ instance: Arc pointer, shape: ContextShape, n_threads }`, recorded at
  creation:
  - At lease time `Arc::ptr_eq` with the executing backend is checked. It holds by
    construction and is kept as a guard: a mismatch refuses the request and taints the
    context.
- **`reset()` steps:**
  1. `clear_kv_cache()`: `llama_memory_clear(mem, true)`, which clears metadata **and**
     data buffers. Keeping `data = true` is the conservative choice; its cost is measured
     (§10).
  2. `reset_timings()`.
  3. Verify `pos_min(0) == -1`, `pos_max(0) == -1`, `n_ctx()` equal to the binding, and
     `n_seq_max() == 1`.

  Any mismatch is an error. A test-only hook can force a failure.
- **State that is not in the context, or is always overwritten:**
  - The sampler chain, including `dist(42)`, is rebuilt per request.
  - The stop closure is a per-call argument and is never stored.
  - `llama_set_abort_callback` is never called.
  - No LoRA adapters, control vectors, backend samplers or session state are used, and
    embeddings are off.
  - `output_reserve` resets `output_ids` and `n_outputs` on every decode
    (llama-context.cpp:2271).
  - `ensure_prompt_room` requires at least one prompt token, and prefill always decodes
    it, so stale logits are never sampled.
  - `llama_memory_clear` does not set `sched_need_reserve` (llama-context.cpp:617), so the
    reserve cost does not return on the first decode.

### 3. Refiller: `engine/gguf/context_refill.rs` (new; findings 5 and 6)

Discarded contexts are replaced **off the request path**.
- **Thread:** one `std::thread` per prepared generator, `gg-core-ctx-refill`. It holds an
  `Arc<LlamaBackendInner>` and the pool's `Arc`, and receives slot indexes over a channel.
- **Refill:**
  - It creates a context under the slot's **still-charged** reservation; a discard never
    credits budget.
  - On success it puts the context into the slot (`live += 1`, `refilling -= 1`, notify).
  - On failure it logs an `error`, leaves the slot empty (`refilling -= 1`) and waits for
    the next request. There is no retry loop.
- **Shutdown:** `GgufGenerator::drop` closes the channel and **joins** the thread before
  the pool and `inner` drop. Its `Arc` is therefore gone before the `Resident` credits
  budget (I5). An in-progress refill can delay the generator's destructor by up to one
  context creation (about 1.2–3.6 s). Destructors already run off the lifecycle locks
  (`lifecycle_resident.rs`).

### 4. Backend split (finding 8, Section 4 Razor)

- **`backend.rs` (621 lines today):** keeps load, tokenizer, `create_context`
  (`pub(super)`, which increments the creation counter) and speculative helpers.
  - The request execution moves to the new `engine/gguf/execute.rs`:
    `generate_in(ctx, …)`, `stream_in(ctx, …)`, `sample_loop`, `emit_token` and
    `flush_sanitizer`.
  - The real-model regression test moves to `backend_real_tests.rs`.
  - Target: `backend.rs` at most 250 lines.
- **`generator.rs` (274 lines today):**
  - The advanced-only accessors move to `generator_speculative.rs`.
  - The pool wiring (prepare, lease, accounting) is the new `generator_pool.rs`.
  - Target: at most 250 lines.
- Every new file is at most 250 lines, every function at most 40 lines, and nesting at
  most 3.
- The transient-context wrappers `LlamaBackendInner::generate/_cancellable/_stream` are
  **removed**. Unit tests use a test-only helper that builds a one-slot pooled generator.

### 5. Generator API and callers (finding 3)

- **Constructors:**
  - `GgufConfig` gains `n_contexts: u32` (default **1**).
  - `pub fn GgufGenerator::load(id, path, &GgufConfig)` returns a **prepared** generator
    with `n_contexts` contexts. It does this without admission, for callers without
    limits: tests and the standalone `load_gguf_model`.
  - `pub(crate) fn load_unprepared` is used only by the admitted path (§6).
- **Callers updated:**
  - tests/concurrent_generation_real_model_test.rs: sets `n_contexts: 2`, so its two
    concurrent threads still run concurrently;
  - tests/e2e_model_test.rs;
  - tests/stream_stall_real_model_test.rs;
  - tests/e2e_speculative_kv_test.rs;
  - src/ipc/server_real_model_tests.rs and server_release_real_model_tests.rs;
  - src/scheduler/worker_streaming_lifetime_tests.rs;
  - the gguf unit tests (backend_cancel*, backend_lifetime, prefill_*,
    stop_observe_real, working_memory_real, speculative_session).
- **Request path** (unary and stream), in this order:
  1. `setup_stop` (resets `LAST_DECODE`, still first);
  2. `pool.lease(stop, max_wait)`;
  3. `execute::generate_in` or `stream_in`.

  A native error (`decode:` or `batch:`) taints the lease. Input-validation errors and
  stops do not; those contexts are reset and verified.
- **Accounting** (finding 11):
  - **`memory_usage()`:** `model.size() + capacity × slot_bytes`. It uses the *capacity*,
    not `live`, because a discarded slot's reservation stays charged for its refill.
  - **`working_memory_estimate()`:**
    - `Some(usize::MAX)` when the shape cannot be bounded;
    - `Some(slot_bytes)` when the pool holds 0 contexts because of the ceiling (§6), so
      admission refuses with today's message;
    - otherwise `Some(0)`. The request still takes a concurrency slot in
      `try_acquire_working`, and the bytes are already resident.
- **`unload`:** closes and joins the refiller, then drops the pool and `inner`.
- **`max_wait`:**
  - **daemon:** the request's remaining deadline, capped at 30 s. Under the daemon, leases
    are bounded by concurrency slots, so a wait happens only while a refill is pending or a
    native task has been orphaned.
  - **embedded:** the same cap.

### 6. Admission at load: one path for daemon and embedded (findings 2, 4, 5)

- **Shared function:** the new `models/model_prepare.rs` provides
  `admit_and_prepare(model, guard, capacity, limits)`. Both
  `prepare_model_admitted_for_workers` (daemon IPC load and startup preload) and the
  embedded loads use it. The embedded loads (ffi/models.rs, python/session.rs and the Rust
  façade if it loads) change to `prepare_model_admitted_for_workers` with the lifecycle's
  limits instead of `load_model_dispatch` plus `lifecycle.load`. Its steps:
  1. Dispatch **unprepared**: weights only, under the file-size reservation.
  2. Get `slot_bytes = model.prepared_slot_bytes()` (a `Model` trait method; the default
     is `None`, so ONNX and mocks are unchanged).
  3. Take the **0-slot case** when `slot_bytes` is `None` or `usize::MAX`, or when
     `per_call_ceiling` is set and `slot_bytes > ceiling`:
     - prepare nothing;
     - the load succeeds as today, and requests are refused as today (`UNBOUNDED`, or the
       ceiling message from `try_acquire_working(slot_bytes)`);
     - this preserves I6.
  4. **Otherwise:**
     - `guard.resize(model.size() + capacity × slot_bytes)`.
     - **If it does not fit, the load fails explicitly** (`ResourceExhausted`, naming the
       pool). This is fail-closed and the pool is never degraded. It removes v1's "degrade
       down to 0", so capacity never depends on transient state.
     - Then `prepare_slots(capacity)`. If preparation fails, the model is dropped **before**
       the reservation and the load fails.
  5. Without limits (bare tests), `GgufGenerator::load` prepares `n_contexts` contexts and
     does no admission, as today.
- **Capacity:**
  - daemon: `ResourceLimits::worker_loops` (= `max_concurrent`);
  - embedded: `limits.max_concurrent()`;
  - neither path mixes the two.
- **Behaviour changes (owner-visible; documented in V1_EMBEDDED_CONTRACT_BASELINE.md and
  RELEASE notes):**
  - (a) A load now needs weights plus the whole pool to fit, where before it needed only
    weights. Replacing a model while the old instance's release is pending can fail the
    new load until the release completes. That is the same rule weights already follow
    today (#219).
  - (b) Embedded GGUF concurrency is bounded by `max_concurrent` prepared contexts. Today
    it is unbounded and each call is unreserved. A call beyond that waits, cancel-aware,
    up to `max_wait`, then is refused with an explicit, retryable error.
  - (c) Embedded loads now reserve their contexts. Before, embedded working memory was
    unaccounted.
  - (d) A load's latency grows by `capacity × context creation`. Prepare runs inside the
    load's existing `spawn_blocking`, which is not cancellable. A daemon shutdown during a
    load waits for it, as today for the weights.

### 7. Lifetime, replacement and shutdown

- An in-flight request holds `Arc<dyn Model>`, which in turn holds the generator, pool,
  refiller and contexts.
- `unload` removes the engine's Arc. The `Resident` release waits for the last holder:
  1. the generator drops;
  2. the refiller is joined;
  3. the contexts drop;
  4. the weights are freed;
  5. only then is the budget credited.
- Graceful shutdown is unchanged.
- Module doc fix (finding 17): prefill.rs:36-37 now says a stopped prefill context is
  "reset and verified, or discarded".

### 8. Speculative paths (assessed, unchanged; finding 14)

- `GgufSpeculativeSession::new`, `generate_from_tokens` and `verify_tokens` keep their
  per-call or per-session contexts.
- They are reachable only through `InferenceEngine::run` with the `advanced` feature and
  `spec_config.is_active()` set, which is off by default. The daemon worker path
  (`run_controlled`) never reaches them.
- I1 and its counter test are scoped to non-speculative paths.

### 9. Worker binding (finding 15)

- The pool's capacity is the daemon's worker-loop count.
- A context is held exclusively by the one native execution a worker loop runs, and its
  binding records that worker's split `n_threads`.
- There is no static loop-to-slot affinity, because native calls run on Tokio's blocking
  pool, not on loop-owned threads.

**This reinterprets the owner's wording: it needs the owner's explicit acceptance before
merge.**

## Deterministic regressions

**Pool unit tests (fake `Reusable`, all feature sets):**
- reuse returns the same instance;
- concurrent leases are exclusive (threads);
- exhaustion waits, then is refused after `max_wait`;
- a stop during the wait returns `Stopped` within one poll step;
- a reset error discards and requests a refill;
- a panic while leased discards;
- a taint discards;
- a refill restores `live`;
- `Unavailable` is returned when nothing is live or refilling;
- prepare-twice is refused, and a partial prepare drops everything;
- **`lease()` latency does not depend on a concurrent slow reset** (a fake reset sleeps
  200 ms; another lease of a free slot completes in under 5 ms).

**Admission tests (fake `Model`, no native code):**
- the full pool fits: the reservation equals `size + capacity × slot_bytes`;
- the pool does not fit: the load fails, the model is dropped before the reservation, and
  `current_memory` returns to baseline;
- unbounded: 0 slots, the load succeeds, and the request is refused with `UNBOUNDED`;
- `slot_bytes > per_call_ceiling`: 0 slots, and the request is refused with today's ceiling
  message;
- a failed prepare: the model is dropped before the reservation;
- the embedded load reserves its contexts.

**Real-model tests** (existing fixture; they skip on an LFS pointer unless
`GG_CORE_REQUIRE_REAL_MODEL=1`):
1. **I1:** the creation counter does not change across unary, stream, cancelled and errored
   requests (non-speculative).
2. **Cancellation during preparation** (deterministic):
   - a test hook between lease and the first checkpoint raises cancel;
   - the stop is observed with phase `prefill` and `done 0`, with no decode and no context
     creation;
   - the lease is returned with a verified-empty KV;
   - a second case raises cancel while the request waits for a lease held by another
     thread, and gets `Stopped` with no creation.
3. **Reuse, cross-request and I7:**
   - prompt B on a context that previously ran prompt A produces output byte-identical to
     B on a fresh generator;
   - this is checked for greedy, temperature 0.8 / top_p 0.9, and repetition penalty 1.3
     (sampler and RNG state is per request);
   - after return, `pos_min` and `pos_max` are -1 and `n_seq_max` is 1.
4. **Cross-tenant:** tenant A's long secret prompt, then tenant B. B equals a fresh run,
   and B's output tokens contain no 8-token window of A's prompt.
5. **Reset failure:**
   - a forced failure discards and `live` drops;
   - the refiller restores it on the refiller thread (asserted by thread name), not on a
     request thread;
   - the next request is served;
   - the reservation stays unchanged throughout.
6. **Concurrent requests:**
   - capacity 2: two concurrent requests use distinct contexts;
   - a third waits, and then succeeds once one returns, or is refused at `max_wait`.
7. **Model replacement:**
   - an in-flight request keeps the instance alive after `unload`;
   - `current_memory` returns to baseline **only after** that request returns and the
     `Weak<LlamaBackendInner>` is dead;
   - a reload then succeeds.
8. **Shutdown:** dropping a prepared generator, including one with a refill in progress,
   joins the refiller and frees every context and the weights (`Weak` dead).

## Qualification (offline VM `ggcore-qual`, exact new head)

- Native gate: fmt, clippy, deny, and every feature test set.
- Real-model tests, including the integration tests in `tests/`.
- Resource probes A–E.
- Active/queued shutdown probe and crash scan.
- **The N7 matrix, unchanged**, with the host load logger running. R1–R8 are reported;
  R5, R6 and R7 are must-hold.
- **Benchmark §10:** for the new head and `f6170bc`, under the same conditions, measure:
  - first request after load versus steady state (10 requests);
  - per-request reset cost per N7 ctx cell;
  - S3→S4 and end-to-end deltas;
  - load-latency growth.

The `f6170bc` evidence stays historical. It does not qualify this implementation.

## v3 amendments (audit of v2: blocking A–C; conditions D–J)

These amendments supersede the sections they name.

### A. Final-drop thread and refiller join (§3 and §7)

- **New `Model` method:** `release_may_block() -> bool`, default `false`. For GGUF it
  returns true while `refilling > 0`.
  - Once only the lifecycle holds the `Arc`, no request runs, so no new discard can start.
    The value can only change from true to false.
- **Where the final drop runs:** for such a model, `Resident::release`, the deferred
  supervisor `PendingRelease::finish`, and the failure paths do not drop it on the calling
  thread. The failure paths are the `load_reserved` refusal and
  `release_prepared_reservation`.
  - A dedicated `std::thread` named `gg-core-release-blocking` does the work, in this
    order:
    1. drop the model;
    2. join the refiller;
    3. drop the guard, which credits the budget;
    4. signal `done`.
  - The calling thread is never a Tokio executor thread and never the shared
    `gg-core-release` loop.
  - If that thread cannot be spawned, the release is retained fail-closed: the budget is
    not credited and an error is logged. This is the existing pattern for a
    destructor-panic retain.
- **Joining the refiller:**
  - `GgufGenerator::drop` closes the channel and joins the refiller.
  - A refiller panic (`join` returns `Err`) is logged and does not propagate; the contexts
    the refiller held unwound with its thread.
  - The budget is credited only after the join returns, because the guard drops after the
    model.
- **Spawn failure at load:** if the refiller thread cannot be spawned, `prepare_slots`
  fails, and so does the load.
- **Tests:**
  - lifecycle: a fake `Model` with `release_may_block` set and a 2 s drop. `unload` on a
    current-thread runtime returns in under 100 ms. `current_memory` is credited only after
    the drop completes. A second model's release is not delayed.
  - real model: dropping a generator with a refill in progress joins it, after which
    `Weak<LlamaBackendInner>` is dead.

### B. Discard and refill ordering (§1)

- **Order on every discard path** (panic, taint, reset error):
  1. `drop(context)`: the native `llama_free` completes;
  2. lock: `live -= 1`, `refilling += 1`;
  3. unlock;
  4. send the refill.
- The refiller creates a context only after it receives the request, so two contexts never
  share one slot's reservation.
- **Pool test:** a counting fake shows that live contexts plus contexts being created never
  exceed `capacity`, across concurrent discards and refills.

### C. Thread split separated from capacity (§5 and §6)

- **New signature:** `admit_and_prepare(model, guard, PoolSpec { capacity, threads_split })`.
  - `threads_split` feeds `gguf_load_config` and `per_context_for_host` at dispatch.
  - `capacity` sizes the pool.
- **Daemon:** `capacity = threads_split = worker_loops`, which is unchanged behaviour.
- **Embedded (FFI, Python, façade):** `capacity = max_concurrent` and `threads_split = 1`,
  which keeps the V7 single-context thread contract. A single embedded caller keeps its
  full threads. At full embedded concurrency the CPU is oversubscribed exactly as it is
  today, where each embedded call already uses all threads.
- The binding records `n_threads`. This choice is stated in
  V1_EMBEDDED_CONTRACT_BASELINE.md.
- **Test:** the binding's `n_threads` equals `per_context_for_host(env, 1)` on the embedded
  path and `per_context_for_host(env, worker_loops)` on the daemon path.

### Conditions D–J (checked at substantiation)

- **D. Refill retry:**
  - A lease that finds no live and no refilling context while some slots are empty
    enqueues a refill, without blocking. It then waits, cancel-aware, as in §1.
  - The refiller retries a failed creation at most once every 5 s, each time on the
    refiller thread.
  - `status()` (capacity, live, refilling, discards, last error) is logged on every change
    under `gg_core::context_pool`.
  - Surfacing it through the IPC health and status contract is an additive API change, so
    it goes with the #268 CLI/status work and is not part of this PR.
- **E. Windows timer granularity:**
  - `Condvar::wait_timeout(1 ms)` can sleep for about 15.6 ms on Windows, because the
    timer tick is coarse. A stop observed **while waiting for a lease** therefore has a
    platform bound of about 16 ms.
  - The pool test asserts under 50 ms.
  - N7 is single-client and never waits for a lease, so R5's measurement is unaffected.
    Any N7 lease wait observed is reported, never excluded.
- **F. `n_seq_max`:** asserted equal to 1 on `LlamaContextParams` at creation and recorded
  in the binding. Reset verifies `pos_min` and `pos_max` for seq 0. No direct dependency on
  `llama-cpp-sys-2` is added.
- **G. Closing I2's public gap:**
  - With limits set, `ModelLifecycle::load` refuses a model whose
    `prepared_unreserved()` is true. That applies to a GGUF generator prepared through
    the public `GgufGenerator::load`.
  - Admitted loads use `load_reserved` through `admit_and_prepare`.
  - Tests that use a limits-bearing lifecycle switch to the admitted path.
- **H. Error codes:** the FFI and Python loads keep today's codes:
  - `LoadError` maps to a specific `CoreErrorCode`;
  - a backend failure maps to `ModelLoadFailed`;
  - a pool that doesn't fit maps to the existing resource-exhausted code.

  An ABI test covers each.
- **I. N7 headroom:** before the matrix, record guest RAM, the effective
  `GG_CORE_MAX_TOTAL_MEMORY` and every cell's reservation, `size + 2 × slot_bytes`. A cell
  that cannot load is a FAIL that is reported. Its thresholds and budget are not changed to
  make it fit.
- **J. Wording:** the 0-slot handling applies to GGUF only. ONNX (`prepared_slot_bytes()
  == None`) keeps its current fallback admission. In the 0-slot cases `memory_usage ==
  model.size()`, because capacity is 0.

## v4 amendments (audit of v3: blocking K1, K2; condition G moved)

These amendments supersede A, B, D and G where they conflict.

### K1. Slot state machine

- **States:** each slot has exactly one state: `Live(C)`, `Leased`, `Empty` or
  `Refilling`. A state changes only under the pool lock.
- **Transitions:**

  | From | To | When |
  |---|---|---|
  | `Live` | `Leased` | `lease()` takes the slot. |
  | `Leased` | `Live` | A verified reset puts it back. |
  | `Leased` | `Empty` | A discard. B's order holds: the context is dropped *before* the lock is taken. |
  | `Empty` | `Refilling` | An enqueue claims the slot, once, under the lock. A slot that is already `Refilling` is never enqueued again. |
  | `Refilling` | `Live` | A refill succeeds. |
  | `Refilling` | `Empty` | A refill fails. The time of the failure is recorded. |

- **Enqueue sources:**
  - a discard;
  - a lease that finds no `Live` slot, at least one `Empty` slot, and no failure within the
    last 5 s.

  Each source claims an `Empty` slot under the lock before it sends that slot's index.
  Concurrent leases therefore claim at most one slot each, and only an `Empty` one.
- **Refiller loop:** `recv_timeout(5 s)` on the channel. Closing the channel wakes it at
  once and the thread exits.
- **Before each creation, under the lock:**
  - the shutdown flag must be clear;
  - the slot must still be `Refilling`.
- **No timer creates on its own.** A creation only ever answers a claimed slot. The
  "retry" is a lease-triggered enqueue made after 5 s have passed since the last failure.
- **`release_may_block()`:** true when any slot is not `Live`, that is, `live < capacity`.
  Once the lifecycle is the sole owner, no lease or discard can happen and enqueues stop,
  so the value can only go from true to false: a `Refilling` slot ends as `Live` or
  `Empty`, and `Empty` stays `Empty`.
  - Routing a model whose only non-`Live` slots are `Empty` to the blocking thread is
    harmless: its drop is quick.
- **Fail fast after a failed refill:** if a lease finds no `Live` slot and no `Refilling`
  slot, and a refill failed within the last 5 s, it returns `Unavailable` at once. The
  error is explicit and retryable, and the lease does not wait `max_wait`.
- **Tests:**
  - **counting fake:** live contexts plus contexts being created never exceed `capacity`
    under any of these:
    - concurrent discards;
    - concurrent lease-triggered enqueues (16 threads leasing at once with every slot
      `Empty`);
    - a failure followed by a retry 5 s later;
  - unload while the refiller sits in its `recv_timeout` backoff does not block the calling
    thread for more than 100 ms;
  - setting the shutdown flag while a slot is `Refilling` and the refiller has not yet
    started creating means no creation happens.

### K2. Routing inside `Resident::drop`

- **Where the routing lives:** `Resident::drop` itself checks
  `model.release_may_block()` when it is the sole owner. Every path that ends a resident
  reaches `Resident::drop`, so none is listed by caller:
  - `release`;
  - the supervisor `finish`;
  - the `PendingRelease::drop` fallback;
  - the `load_reserved` refusal (`drop(entry)`);
  - `release_prepared_reservation`;
  - `ModelLifecycle` teardown through `index.residents`.
- **When it blocks:** the resident moves, whole, to a new `gg-core-release-blocking` thread.
  - There is **one thread per such release**. These are bounded by the number of models
    with a non-`Live` slot at release, which is at most the number of loaded models.
  - That thread runs the existing non-blocking drop body: model, then guard. `done` is
    signalled by the caller's channel, which moves along with the resident.
- **Spawn failure:** if `std::thread::Builder::spawn` fails, **both** the model `Arc` and
  the guard are leaked with `mem::forget`, and an error is logged. Neither is dropped on
  the calling thread.
- **Tests (fake `Model` with a 2 s drop and `release_may_block` set):**
  - each of `unload`, `load_reserved` refusal, lifecycle drop and the supervisor `finish`
    returns on a current-thread runtime in under 100 ms;
  - the budget is credited only after the 2 s drop completes;
  - the spawn-failure branch is covered by a test hook that forces the failure. It asserts
    the budget is never credited and that no drop runs on the caller.

### G (moved). The unreserved-pool refusal lives in `load_reserved`

- **Where:** the refusal is checked in `ModelLifecycle::load_reserved` whenever limits are
  set, whether or not a reservation is passed. `load` delegates to it.
- **What it refuses:** a model whose `prepared_unreserved()` is true. That is every
  generator built by the public `GgufGenerator::load`.
- **Admitted generators:** built by `load_unprepared` plus `admit_and_prepare`. For them
  `prepared_unreserved()` is false.
- **Tests:** `load_reserved(None)` and `load_reserved(Some)` with a model prepared through
  the public constructor are both refused, and `current_memory` returns to baseline.

## Ledger

The audit is recorded in `GGUF_WORKER_CONTEXT_REUSE_AUDIT.md`. Its META_LEDGER entry is
numbered at integration, after #312 (#208) and #164 (#209).
