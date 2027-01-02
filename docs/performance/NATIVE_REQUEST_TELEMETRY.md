# Request-scoped native timing bridge (#154 / #156)

Research branch only. This change is deliberately opt-in and does not change V1 IPC schemas, public SDK/ABI, inference scheduling, cancellation decisions, backend selection, security boundaries, model files, or release artifacts. It is not a compiled or accepted runtime candidate until the Rust feature builds, checks and native controls pass on an authorized allocation.

## Producer contract

At the existing successful daemon stop-trace initialization, set both `GG_CORE_STOP_TRACE=1` and `GG_CORE_PERF_TRACE=1` for a separate, authorized development daemon. Neither flag alone enables per-request timing. The existing bounded, nonblocking stderr JSON line writer is reused; no new socket, wire field, network path, persistence, or user-provided output path. Use an isolated, synthetic workload and an externally captured **complete original stderr** for each daemon process. Preserve the exact executable/package/runtime source identity as in the campaign runbook. Never log credentials, prompts, raw generated text or token IDs in the new events. The general daemon stderr may still contain other diagnostics; treat it as controlled evidence and never ingest private prompts.

The authenticated streaming relay associates its existing V1 numeric request ID with the token sender only when the trace is active. The synchronous GGUF worker owns a thread-local scope, cleared/restored on return or unwind. Nested use is marked inconsistent and cannot qualify. No Tokio task-local state is assumed across worker hops. Existing ordinary cold and scoped-prefix prefill hooks publish completed prefill facts; only the ordinary stream loop records the first non-EOG sample and the completed one-token decode commits already counted by process-wide metrics. No extra GPU synchronization or kernel timestamps are introduced. Greedy decoding, sanitation and output order remain unchanged; trace work adds measurement overhead that must be independently bounded before any performance comparison.

The trace emits one `performance trace started` after `stop trace started`, with schema 1, PID and drop counter, then one `native request timing` event before the worker terminal is sent, with these fields:

| Observation | Definition |
|---|---|
| request_id, pid | Existing authenticated wire request ID and daemon process ID; not the secret session ID |
| native_ttft_ns | Host monotonic time from synchronous engine worker entry to first sampled non-EOG token; includes model admission/lease wait, tokenization and prefill, excludes sanitization/IPC delivery after that sample; not client TTFT or GPU kernel time |
| prompt_tokens, prefill_tokens, reused_tokens, prefill_ns | Actual completed prefill: total accepted tokenizer count, fresh decoded positions, retained prefix positions and existing host prefill duration (seating/reuse preparation occurs earlier) |
| decode_commits, decode_ns | Successful one-token native commits and total host times, excluding sampling, EOG, final uncommitted output and stream waits |
| sampled_non_eog | Number of sampled non-EOG tokens, even if a downstream send fails; not an unconditional completion count |
| terminal_prompt_tokens, completion_tokens | Worker usage only if worker returned a clean result; must agree with terminal wire counts before joining |
| stop_phase | First observed cooperative checkpoint (setup/prefill/decode), if any. Not caller stop time, quiescence, or memory-reclamation proof |
| worker_elapsed_ns, worker_ok, consistent, dropped | Worker scope elapsed time, result presence, single-phase consistency and existing writer drop count; absent/failed/partial observations do not establish success |

No phase duration is inferred from process deltas or client first-visible text. A zero elapsed measurement stays unmeasured in the campaign schema. EOG is excluded from first sample and generated counts. The stream's final non-EOG token may not require a native commit. Actual GPU utilization, loaded model identity, per-request physical VRAM, resolved security, quality/truncation, greedy-prefix fingerprints, and drain/unload/reload proof are **not** asserted by this bridge. Host process/device observations in the prior collector remain wave-level; they cannot be divided across overlapping requests.

## Evidence adapter

The Windows capture now writes producer schema `gg-core-m34-m35-capture-v2`. It generates a fresh 128-bit capture nonce and derives a distinct 63-bit positive V1 wire ID for every invocation/wave/slot. Collision check is performed before requests; the exact producer nonce and request IDs are retained. Legacy V1 receipts are still normalizable as before, but their sequential IDs cannot join this daemon trace. Python/Rust handle IDs as exact integers; do not round-trip these receipts through a JavaScript floating-point number representation.

Capture using the existing authenticated [capture and normalization runbook](PERFORMANCE_CAPTURE_NORMALIZATION.md). Then preserve/pin the full daemon stderr alongside the exact V2 producer and host records, independently approved plan and package/host/security artifacts. Keep raw credentials and model text outside the evidence bundle. One startup marker and one performance marker must precede request receipts; duplicate request IDs, malformed JSON, process mismatch, dropped trace lines, impossible phase/timing/terminal-count relations, or stale nonce bindings refuse the join. Unmatched requests, inconsistent workers, refused/cancelled/deadline requests, missing native phases and wire/worker disagreement are not promoted to successful data. A clean worker receipt is never sufficient by itself: the clean IPC terminal must match, and the worker duration must fit the client QPC request window.

Use an offline, fresh functional-supplement filename:

```text
python scripts/qualification/performance_native_trace.py
  --plan PLAN --plan-sha256 PLAN_HASH
  --bundle BUNDLE
  --producer PRODUCER_NAME --producer-sha256 PRODUCER_HASH
  --host HOST_NAME --host-sha256 HOST_HASH
  --trace DAEMON_STDERR_NAME --trace-sha256 STDERR_HASH
  --output NATIVE_FUNCTIONAL_NAME
```

This output is a normalizer-compatible functional receipt, **not** acceptance. It contains request-specific timing records and the pinned original stderr attachment. It intentionally leaves other functional, device, quality, security, memory and release controls NOT_RUN/unknown. Use the prior normalizer and campaign screen on these exact pinned bytes, with independently observed remaining evidence attached only after review. Do not edit away failures or substitute another daemon log. The adapter validates internal consistency and custody, not independent truth of the underlying capture; no local run is required to execute its synthetic test suite.

## Verification scope

Run `python -B -I -m unittest discover -s scripts/qualification -p 'test_performance*.py'` from the repository root. The existing 55 tests and new native-join tests exercise the offline paths only. Rust unit tests are authored for scope isolation, nested unwind, phase accounting, exact emitted trace shape, stop and zero-observation behavior; the current cloud environment lacks cargo/rustc. Compilation, feature matrix, lint, trace-on/off equivalence, overhead, actual Windows/CUDA/CPU models, and cancel/deadline worker release remain unverified. Do not merge, release, launch native testing automatically, or claim acceptance from synthetic checks.
