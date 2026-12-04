# GG-CORE v1.0.0: status and decisions needed (2026-11-09)

This is a review brief for an independent reviewer. It covers what was done in this working session, how it was verified, what is still unproven, and the decisions only the owner can make. Repository: `MythologIQ-Labs-LLC/GG-CORE`. Everything below can be checked against the cited PRs, issues and commits.

## 1. Goal and constraints (owner-set)

- **Target:** GG-CORE **v1.0.0**, a complete, model-agnostic, standalone local inference runtime, long-lived and stable. The full definition is in issue #157.
- **Priority:** **CoreForge development is paused** until GG-CORE reaches v1.0.0. CoreForge's PR #749 is checkpointed cleanly at `efe12904`.
- **Frozen:** `v0.10.0-rc.1` (source `fd9ee79`) stays unmodified, and CoreForge's pins are untouched.
- **Security boundaries:**
  - **IPC only**, with no HTTP anywhere in v1.0.0. That was decided this session.
  - No network or download path in the inference daemon.
  - Changes graded L2/L3 need a plan and an adversarial audit, `/ql-audit`, before implementation.
  - Code limits: functions ≤ 40 lines, files ≤ 250 lines, nesting ≤ 3.
- **CI budget:** validate locally first. Use draft PRs, push once per fix, and re-run a failed workflow at most once.

## 2. Owner decisions made this session

| Decision | Choice | Recorded |
|---|---|---|
| Merge the qualified v1 stack | Merge #165–#177 in order, as one integration | #161 |
| Default total memory budget | 50% of system RAM | #161 |
| Windows C/C++ runtime (#162) | App-local Microsoft-signed VC++/OpenMP DLLs (#166). The owner accepts the redistribution licence and the obligation to keep the DLLs serviced. | #162 |
| CPU threads per concurrent request | Per context, use `max(1, cores ÷ workers)`, with an explicit override | #161, PR #179 |
| OpenAI-compatible HTTP API (#159 Q2) | **IPC-only for v1.0.0**, with no adapter | #159 |
| Upstream llama.cpp memory-retention bug | File it upstream | utilityai/llama-cpp-rs#1194 |

## 3. What landed on `main`

PR #178 merged as `3bc3e42`. All 15 CI checks passed: Linux, Windows and macOS for fmt, clippy and tests, every feature set, cargo-deny and CodeQL. The ten source PRs show as merged:

| PR | Change |
|---|---|
| #165 | Windows named-pipe backlog and retry for busy clients. Fixes `ERROR_PIPE_BUSY` (#163). |
| #166 | Package the authenticated Microsoft VC++/OpenMP runtime, for clean Windows installs (#162). |
| #168 | Opt-in Qwen2.5 chat template for the standalone CLI (#167). |
| #170 | Fail closed on unsupported model formats and capability claims (#169). |
| #172, #173 | Typed embedding/classification engine, plus authenticated typed IPC (#171). |
| #174 | Model weights are charged once at load, with checked, race-safe memory reservation (no overflow). |
| #175 | ONNX classifier weights are reserved in the shared memory budget. |
| #176 | Each request reserves its working memory, estimated from model metadata, before any native allocation. Shapes that can't be bounded are refused, failing closed. |
| #177 | A stalled stream reader can no longer hold a worker. `max_concurrent` worker loops run, with fair rotation across queues. |

Two follow-up fixes went in on #178 itself after CI on newer Rust (1.99) found them:
- `fetch_update` is deprecated in Rust 1.99, so it was replaced with a compare-exchange loop that still builds on Rust 1.97, the minimum supported version.
- Two fixes for test flakiness or failure:
  - A fairness test that depended on timing was made immune to scheduler jitter.
  - The daemon's real-model tests now skip when the model file is only a Git LFS placeholder.

## 4. Evidence

All native runs used an **offline** Hyper-V VM: Windows Server 2025, CPU only, no network adapter connected. It was resized this session to 12 vCPU / 24 GiB, with an extra 120 GiB data disk.

- **Integrated tree, Rust 1.97:**
  - fmt and clippy are clean on 5 feature sets;
  - the default suite has 1428 passing tests, 0 failing;
  - the full suite (`onnx,gguf,ffi`) has 1510 passing, 0 failing.
- **Integrated tree plus fixes, Rust 1.99.1:**
  - clippy is clean on default, advanced, ffi, onnx and gguf;
  - the default, advanced and full suites pass 1428, 1563 and 1510 tests respectively, with 0 failures.
- **Working-memory estimate against measured peaks** (flash attention forced off). Covers Qwen2.5-0.5B, SmolLM2-1.7B and Phi-3.5-mini at n_ctx 2048, 4096 and 8192: 9 of 9 cases stay within the estimate, with **minimum headroom 1.27×**.
- **Memory-failure recovery:**
  - Concurrent model loads: peak memory falls from 2,477 MB before the fix to 1,161 MB.
  - Failed native allocation: llama.cpp kept 845 MB after a failed compute-buffer allocation. That now drops to **0 MB**, because GG-CORE refuses the request before it reaches llama.cpp.
  - Explicit-limit refusals are deterministic, and a concurrent stream stays byte-identical.
- **Concurrency** (Qwen2.5-0.5B, 128 tokens):
  - All 128 concurrent streams matched the serial output exactly, with 0 errors.
  - With the thread policy in #179, aggregate throughput rises from 82.5 to 93.4 tok/s at 1 worker, 85.0 to 102.2 at 2, 94.9 to 160.2 at 4, and 99.9 to 163.3 at 8.
  - The p95 total latency at 8 workers falls from 11.1 s to 6.0 s.
- **Multi-model:** all 5 models (3 GGUF, 2 ONNX) were resident together under the default total, with 0 refusals, 0 failed requests, 0 allocation failures and flat idle memory after unload/reload cycles.
  - The earlier "Phi-3.5 refused" result only happened because the budget was too small for five models: 6 GiB total (half of a 12 GiB VM).

## 5. Open work in flight

- **PR #179 (draft):** the per-context thread policy. It passed audit after one veto, is green on Rust 1.97 and 1.99.1 on the VM, and **has not had CI**. CI runs once when it is marked ready.
  - Change to the public Rust API: `models::load_model_from_path` and `models::load_model_dispatch` gain a `workers: usize` argument.
- **Upstream bug:** llama.cpp keeps memory after a failed compute-buffer allocation. It is filed as utilityai/llama-cpp-rs#1194, against the vendored copy. It has **not** been re-tested on current `ggml-org/llama.cpp` master and is **not fixed** upstream; GG-CORE only avoids triggering it.

## 6. Not qualified (do not advertise)

- GPU/VRAM, and accelerators of any kind.
- Linux/macOS runtime behaviour, beyond CI unit and integration tests. No real-model or packaged testing was done on either.
- Model architectures other than qwen2, llama and phi3. Recurrent, hybrid and MoE models are refused by design.
- Quantized KV cache, and n_ctx above 8192.
- Model hot-swap and switching with real memory reclaim (#137).
- Kubernetes health and observability (#164).
- Azure-signed release artifacts. Signing happens only at release time.
- The daemon's own idle memory, which is not counted in the budget.
- Performance compared against reference runtimes.

## 7. Decisions needed from the owner or reviewer

1. **PR #179: accept the thread policy and its API change?** The trade-off: at 4 workers, Phi-3.5 per-request latency rises from at most 9.4 s to at most 10.9 s, in exchange for about 1.7× aggregate throughput.
   - It also adds a public Rust API parameter (`workers`). Should v1.0.0 accept that, or should it be hidden behind a default?
   - If accepted, mark #179 ready. That spends one CI run (Linux, Windows and macOS).
2. **#160, the v1.0.0 capability boundary and compatibility matrix.** This is the largest open decision, and it blocks the GO/NO-GO gate (#161). It needs explicit IN/OUT dispositions for:
   - GPU (CUDA/Metal);
   - ONNX text generation (#115);
   - BitNet (#48–#51);
   - MoE;
   - paged KV;
   - speculative decoding;
   - encrypted model loads;
   - A/B testing and canary;
   - multi-model routing;
   - Kubernetes observability (#164);
   - Linux/macOS as supported platforms;
   - the exact model matrix: at least two non-Qwen GGUF families. SmolLM2 (llama architecture) and Phi-3.5 are already verified.
3. **#161, the GO/NO-GO gate and milestone order.** It covers:
   - how many `v1.0.0-rc.N` candidates to cut;
   - the clean-install, upgrade and rollback journeys;
   - the per-platform security disclosures.

   Windows Job Objects give no principal, network or filesystem isolation, and macOS has no daemon sandbox.
4. **#137 / #153, model switching.** Choose warm/cold transition semantics and the memory-acceptance rules. This is the next large implementation item once the scope is set.
5. **Housekeeping:** #169 and #171 are still open even though their PRs (#170, #172, #173) merged. Close them as fixed, or keep them open for installed or packaged acceptance?
6. **Memory default:** keep the total budget at 50% of RAM? The alternative is a different fraction or fixed reserve, to cover the daemon's own unbudgeted memory.

## 8. Suggested next steps (pending the decisions above)

1. Decide #179, then merge it after its one CI run.
2. Settle the #160 scope matrix. Without it, "full functionality" can't be tested.
3. Plan and audit model switching (#137/#153). Then implement it and qualify it on the VM with real A→B→A memory reclaim across GGUF and ONNX.
4. Kubernetes exec-probe health and observability (#164), if it is IN.
5. Build the clean-install Windows package plus Azure Artifact Signing, then cut the `v1.0.0-rc.1` integrated candidate. Only after all IN scope is implemented.
