# v1 accelerated delivery — assurance and integration register

Updated 2026-12-02 at activation. This register is prospective; exact run receipts and canonical ledger/issue records remain authoritative. All rows are HOLD or NOT RUN unless specifically noted. No release GO.

| ID / risk | Candidate at activation / lane | Development state and evidence | Required next evidence / due |
| --- | --- | --- | --- |
| A01 L3 | #314 `4089f2e8683616bb23bffe36c4d4230eebd6d549` / ChatGPT integrator | Imported into isolated v1 baseline, not main. Allocation A on 94d092e: 13/14 Rust jobs PASS, cargo-deny FAIL (yanked pin-project-lite). Corrected 0.2.19 lock statically verified against registry and six consumer requirements. | Cargo resolver from predecessor and locked metadata/build/deny; independent exact-head review before C1 dependency reliance; complete integrated matrix and Helm/benchmark contracts by C5. Installed K8s and real cross-backend evidence still required per #164/#196. |
| A02 L3 | #226 `0d243410ed9f7e9dfc1dcae077c3065fe8c6be9a` / Claude native lane; ChatGPT integration | Hosted Rust 14/14, CodeQL/N7 preflight PASS on historical exact head. Native 1131071 receipts include N7, reclamation, graceful exit, real-model tests and WER scan; successor test-only change previously reviewed. Prospective combined tree d1066a442677636f4c172040db141699b94708c4 predates pin correction. NOT integrated here. | Reconcile actual v1 base and ledger, preserve P0 semantics, verify Cargo/targeted lifetime/ownership/cancel/reclamation, independent review and fresh applicable native evidence because dependency and integrated tree changed. C1 then C5; #219/#184 remain open until accepted. |
| A03 L3 | #50 `a71cecf0ef40da64766a5e4eddede123f51e47f2` / Claude allocation C | Existing mapped model custody candidate; Linux loader mutants require actual capable environment; do not count FIFO mutation as equivalent. | Current Claude status/readback, exact Linux loader mutation results, custody regression and integration review, C1/C5. |
| A04 L3 | WS2 `da5aa201a7bdb23e2bbd95be23d310be62947305` / Claude allocation B; existing #211 `50069a7b31c813786e33f2d3dc3272845daf3654` | Active branch separately owned; status must refresh. Old #211 is not automatically canonical successor. | Preserve actual switch changes and predecessor evidence; reconcile C1 dependency; bounded switch journal/restart/tombstone, admission, rollback, native Linux/Windows acceptance, policy decision #137 if outstanding; C2/C5. |
| A05 L3 | #224 `8052f4eb39bafdab07c8a342eaeec4f2ad0eab28` / ChatGPT proposed design lane; Claude native validation | Source candidate; context preflight does not prove safe GPU weight loading. | Justified pre-weight admission/device mapping, fail-closed negative controls, native CUDA/Metal peak VRAM and paging, parity and reclamation. C3/C5; no qualified-path claims without receipts. |
| A06 L2 | #268 `09633f7c168a22c6c6258f89e71869a4e88d0f9a`; harness `1e32ecbf7118e7fa1b72a9170d121b171fcd5594` / ChatGPT | Historical Rust/CodeQL/adversarial review pass; proposed null/N/A contract explicitly breaking. Harness staged; real packaged run not executed. | Owner #112 compatibility decision, current source reconciliation, native packaged status and consumer migration, C3/C5. |
| A07 L3 | #305 `be9cf409d300753ab1c5c748d259db69847e2cda`; removal candidate `b7fb1770e80728dd181485fef1fa91c592a46f1b` / ChatGPT dependency lane | Alternative unused interprocess removal statically prunes 14/346 nodes. Complete source scan/resolver/fuzz lock/native not run. | Prefer removal only if exact-tree scan, resolver, lock integrity, fuzz lock disposition and native IPC prove it. Reconcile pin-project-lite fix, review. C1 or defer explicitly to C4 if no dependency reliance; C5. |
| A08 L3 | #160/#161 and #112 / shared | Existing v1 capability and acceptance boundaries; no change or new release authority. | Inventory complete scope and remaining acceptance at C0/C4; full exact final qualification, owner decision at C5. |

**Why defer:** avoid repeated full hosted qualification on incomplete, superseded integrated trees. No deferral of targeted risk-critical checks or controlling acceptance requirements. Before promotion, refresh actual branch tips, current workflow/PR status and each row's evidence. A01 imported but NOT accepted; all other rows remain staged or active externally, not silently merged. No additional CI allocation implied. Previously authorized B/C jobs may finish; do not cancel or restart without coordination.

**Integration coordination:** ChatGPT establishes the initial branch and owns the initial integration receipt; Claude is to report exact current work and coordinate a lease before becoming the active integrator. Use one integrator at a time for shared lock/ledger/branch. Record next actions and exact checkpoint heads in this register; reconcile prospective ledger entries rather than duplicate entry numbers or overwrite chain history. Main and current active PR refs remain unchanged.

## Claude C1/C2 integration update (2026-12-02)

Staged integration, Claude lane: `claude/v1-c1-integration` @ `50c8b70ec0d4086014ad9a211a767416b8c8125c` (develop `df7ecb9` + #226 `0d24341` + #50 `a71cecf`) and `claude/v1-c2-ws2` @ `0e7504fe17513a4c0f5708ad4c891ef8240aa55a` (C1 + WS2 `da5aa20`). Integration lease transferred to Claude on #161 (comment 7359795408); development-integrated once fast-forwarded; not qualified, not main, not released. Evidence: offline VM ggcore-qual (Windows Server 2025, Rust 1.99.1, x86_64-pc-windows-msvc), host copies `D:\ggcore-qual-evidence\v1targeted-20261202\` with SHA256SUMS.

| Row | Update | Evidence on exact tree | Still required |
| --- | --- | --- | --- |
| A01 | Resolver and deny done | Predecessor `94d092e` lock + `cargo update -p pin-project-lite --precise 0.2.19` is byte-identical to `4089f2e`/`df7ecb9` lock; `cargo metadata --locked` PASS; crates.io 0.2.19 not yanked, checksum `f120c8d5...80ffe`. `cargo deny --frozen check` (advisory DB 2026-12-02 `9f3c50a`): `94d092e` FAIL yanked (negative control), `50c8b70` and `0e7504f` PASS all four checks. | Independent exact-head review; full integrated matrix and Helm/benchmark contracts at C5. |
| A02 | #226 merged into C1 (automatic; tree equals prospective `d1066a4`) | C1 Windows: fmt PASS; clippy `-D warnings` default and `onnx,gguf,ffi` PASS; targeted lib (models, provenance, context/generator pools, worker admission/streaming lifetime, lifecycle, shutdown, backend cancel, server release, native block, scheduler, ffi, real-model IPC) 414/414 with real Qwen GGUF staged. | Fresh native N7, resource reclamation, graceful shutdown and crash scan on an integrated release binary (dependency changed; 1131071 receipts do not transfer); Linux targeted lifetime tests; C1/C5. |
| A03 | #50 merged into C1 (source clean; ledger #215-#220 renumbered #221-#226) | C1 Windows: `security_path_traversal_test` 9/9, `security_containment_test` 2/2; `mapped_custody_mutation.py` PASS on clean detached `50c8b70` (baseline 4/4, 3/3 mutant runs killed, restored, clean). Linux on `a71cecf` alone: run 46944616762 PASS incl. public-loader FIFO mutant. | Linux mutation on the integrated tree; backend byte attestation and mapped-file immutability not claimed; C5. |
| A04 | WS2 merged into C2 (one conflict in `backend_dispatch.rs`, #312 custody kept, Razor 250) | C2 Windows: fmt, clippy default + features PASS; full lib `onnx,gguf,ffi` 1254 passed / 0 failed / 1 ignored (pre-existing by-design seccomp unit test); default lib 1155/0; security IT 2+9. Linux on `da5aa20` alone: run 46961105891 PASS (seccomp journal, SIGSYS negative control). | Native switching acceptance S1-S14 on an integrated release binary; Linux journal/seccomp on integrated tree; #137 S9 owner decision; C2/C5. |

New assurance debt:

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A09 L2 | develop ledger Entry #220 records chain `5d394021...` but SHA256(content\|previous) = `3beb539b...`; later entries chain from the recorded value. | Corrected 2026-12-02 by the Claude integrator at owner direction: #220 chain is now `3beb539b...`; #221-#227 re-chained; full-chain validation 0 mismatches. | Closed |
| A10 L2 | Committed `core-runtime/include/gg_core.h` is stale: an `ffi` build regenerates it with added constants and docs only (no function or struct changes). Pre-dates this integration. | Open; diff retained (`gg_core_h_drift.diff`). Regenerate deliberately with FFI review. | C3 (interfaces) |
| A11 L1 | Section 4 Razor debt carried from main/develop: `ipc/handler.rs` 486, `ipc/server.rs` 379, `ipc/protocol_types.rs` 361, `runtime_init.rs` 355, `cli/status_tests.rs` 327, `main.rs` 252, `models/transition_fence_tests.rs` 314 (from #211). Not introduced by C1/C2 except +4 in `server.rs` and +1 in `status_tests.rs` from WS2. | Open | C4 |
| A12 L3 | No local Linux: integrated C1/C2 trees have no Linux targeted run (only per-candidate hosted runs). | NOT RUN; needs owner-authorized allocation or capable lane. | Before C2 seal |
| A13 L2 | Harness defects found and corrected during this checkpoint (my own): `--exact` child filter (WS2 run 46944614958 failed closed), cargo-deny flag and LFS-config clone errors, model-pointer deletion before the mutation step. All failed attempts retained. | Closed (re-run on exact trees) | n/a |

## Integrated standalone journey (2026-12-02, Claude)

| ID / risk | Item | Evidence | Still required |
| --- | --- | --- | --- |
| A14 L2 | `scripts/qualification/standalone_journey.py` + `journey_cli.py` (#161 journey, C2 native targeted probe); 10 harness negative controls (`test_standalone_journey.py`). | Integrated release binary from `cafc57a` (develop `807bca2` tree + harness), `onnx,gguf,ffi`, sha256 `3f396b88...16fd`, offline VM, harness `2ddcdba` (script sha256 `32060803...4f21`): **verdict PASS, 14/14** on a fresh stage: identity, ready, probes, infer, stream, 3-way concurrency, two client-abort streams then service (slot reclaim), wrong/missing-token load refused, traversal/directory load refused with registry unchanged, typed ONNX MiniLM embed (384-d), authenticated A->B->A switch (source refused after each), hard daemon kill + restart (journal 0 -> 2 persisted operations), persisted switch-status, reused operation ID refused, source still serving. 0 crash events, 0 leftover processes. Failed attempts retained: harness ErrorAction abort, `python -I` import, Windows pipe-prefix defect (daemon os error 123). Host evidence `D:\ggcore-qual-evidence\journey-20261202\` (SHA256SUMS). | Linux journey run (A12); graceful-shutdown, N7 and resource-reclamation probes on the same integrated binary for A02; S1-S14 switching matrix for A04; installed (non-staged) package journey at C5. |

## Claude C3 development checkpoint (2026-12-02, owner accelerated directive)

Candidate `claude/v1-gpu-int` @ `507333f` on develop `bda1804`. Contents: #305 interprocess removal + Cargo-regenerated fuzz lock (`ca28808`, `9be97a0`); WS2 offline switch-journal archive (`a5589be`); multi-family chat templates (`6d6e421`); ChatGPT GPU C2 reconciliation `4035922` (#224) + review fixes (`d9b2988`); ChatGPT #186 replay harness `f2cbe0a` + fix (`6eeac1f`); Helm default hardening (`fcd373b`); journey typed/cross-backend steps (`8cf9499`, `499207a`); streaming ingress wording fix (`bd5ebb3`); #50 advisory selection trace `39439af` (owner-approved merge `ffe549e`; plan/audit `docs/integration/V1_SELECTION_TRACE_PLAN.md`: revision 1 VETO, revision 2 PASS with conditions); regenerated `gg_core.h` (`f9ebca0`, `507333f`). Development-integrated, **not qualified, not main, not released**.

Evidence: offline VM ggcore-qual, `Invoke-V1Batch.ps1`, host copies under `D:\ggcore-qual-evidence\` (`v1batch-20261202`, `v1batch2-20261202`, `v1batch3-20261202`, each with SHA256SUMS). Batch 3 on exact `499207a` (source of `507333f` minus the regenerated header, a cbindgen artifact of that same build):

| Check | Result |
| --- | --- |
| `cargo metadata --locked` runtime + fuzz | PASS (runtime 332 packages; fuzz 174, every shared package at the runtime version/checksum) |
| fmt, `cargo deny --frozen check` (advisory DB `9f3c50a`) | PASS |
| clippy `-D warnings` default and `onnx,gguf,ffi`, all targets | PASS |
| lib `onnx,gguf,ffi` (real Qwen GGUF staged) | 1309 passed / 0 failed / 1 ignored (pre-existing seccomp unit) |
| lib default | 1195 / 0 |
| security ITs | 2 + 9 PASS |
| fuzz crate `cargo check --keep-going` | PASS (batch 1 FAIL: stale `fuzz_output_sanitizer` API, fixed `9be97a0`) |
| release `onnx,gguf,ffi` | exe sha256 `2dbf9b82...20ba` |
| `models switch-journal-archive` smoke | refuses without `--confirm` (exit 1); empty base no-op (exit 0) |
| #186 synthetic replay (`history_replay.py`) | **PASS 10/10** (unary + stream: clean, benign history and recovery generate; quoted history and spoofed role refused with the identical message, no partial output) |
| standalone journey | **PASS 17/17**, incl. typed classification (SST-2 labels) and GGUF->ONNX->GGUF cold switch with typed embedding on ONNX and generation on restored A |
| `models select` smoke | advisory trace returned; Qwen refused `unqualified` (no qualified paths, truthful); bad preference exit 2; wrong token refused; registry unchanged |
| crash events / leftover processes | 0 / 0 |

Defects found by these native runs and fixed (failed receipts retained): runtime streaming ingress refusal wording drifted from unary/typed (`bd5ebb3`); harness defects in replay model path (`6eeac1f`) and journey model addressing by file stem (`499207a`).

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A07 L3 | #305 interprocess removal | Exact-tree scan, Cargo resolver, both locks, deny, all builds/tests and native IPC (journey, replay) PASS on integrated tree. Linux NOT RUN (A12). | #305 closable as superseded once develop carries it; Linux at C5 |
| A05 L3 | #224 GPU C2 reconciliation | Source integrated; independent review PASS WITH NOTES after fixes (fail-closed, admission math, custody preserved; CPU defaults unchanged). Native CUDA/Metal execution NOT RUN (no GPU host); `gguf-cuda`/`gguf-metal` not built in CI (workflow edit withheld). | C3/C5, GPU host |
| A10 L2 | `gg_core.h` drift | Regenerated from integrated builds; constants/docs only. Curating exported C constants belongs to #112. | Closed (drift); #112 |
| A15 L3 | #50 selection trace | Additive, authenticated, read-only IPC + CLI; audit PASS (rev 2). Compiled and unit-tested in batch 3; native smoke above. Not a production selection authority. | C5 |
| A16 L2 | Chat templates chatml/phi3/llama3/gemma | Unit + default-ingress tests PASS. Real-model output per family NOT RUN (needs pinned fixtures; #160 scope). | C5 |
| A17 L2 | Helm default securityContext hardening | Static guard PASS. Helm render matrix and installed cluster NOT RUN. | C5 (#164) |
| A11 L1 | Razor debt | `main.rs` held at 252 through the #50 merge; GPU test/script helpers exceed 40-line functions (review note 5). | C4 |

## S9 production policy and #164 chart correction (2026-12-03, Claude)

**Owner decision (2026-12-02, #137 S9):** drain before unload (`ReleasePolicy::DrainBeforeUnload`) is the production switch policy. The original S9 FAIL under the former unload-then-wait baseline stays on record (#137, `V1_COLD_SWITCH_EVIDENCE.md`); this entry does not reclassify it.

Candidate `claude/v1-gpu-int` @ `6b9a598` on develop `372211d`: S9 policy `00dc3ec`, journey drain step `a3e485d`, independent-review fixes `85463b8`; #164 ChatGPT hardening net delta `11f0609` (from `8baa4d2`, defective intermediate `450f5ab` excluded), rollout-mode/selector correction `a362e4f`, `ff79ec4`, `09a9730`; ChatGPT startup probes `d234e5a` (merge `f9a4b84`) and matrix `6b9a598`.

| Check | Exact head | Result |
| --- | --- | --- |
| Independent S9 review | `a3e485d` | PASS WITH NOTES: policy on every operator/IPC path; fence/lease-count race closed under the store lock; unary, streaming and typed requests all fenced and counted; timeout leaves A serving under its handle with budget, source identity and authority intact; no window for B to serve A. Fixed: stale real-model expectation, stale docs, CLI poll budget. Noted: speculative draft lookup (`advanced` feature only, not the scheduler path) bypasses the fence; `release_pending` remains possible only when an earlier unloaded instance of the same id is still releasing. |
| Batch 4 (offline VM) | `a3e485d` | PASS: lib 1310/0 and 1196/0, security ITs, fuzz, release `a0be29f1...`, #186 replay 10/10, **journey 18/18 incl. `drain_refusal`** (switch with a held stream refused "still serving", same handle, target not loaded, model serves after). |
| Batch 5 (offline VM) | `09a9730` | PASS: locks, fmt, deny, clippy both, lib 1310/0 and 1196/0, security ITs, **real-model A->B->A under drain** (`switch-real`: A request in flight when fenced completed on A; private memory 466 MB resident -> 6 MB after final release; handles 74 -> 91), fuzz, release `4c6af8db...`, replay 10/10, journey 18/18; 0 crashes. |
| Helm 3.18.6 render matrix (host, checksum-verified `helm-v3.18.6-windows-amd64.zip` `4263320a...`) | `372211d`, `11f0609`, `6b9a598` | PASS on all three. Overlap checker on the old chart: canary and bluegreen each report 2 overlaps (negative control); 0 after the fix. Default-mode render vs chart 0.8.1: only the `helm.sh/chart` label differs (before the startup probe merge). |
| Static chart Rust tests (`k8s_chart_auth_contract`, `k8s_chart_optional_monitoring`) | `6b9a598` | PASS 5 + 4 (first execution of these in the v1 batches, incl. the A17 hardening guard). |

`6b9a598` differs from `09a9730` only in chart templates, values, the render-matrix script and docs (no Rust source change); its native evidence is batch 5 plus the chart rows above. `gg_core.h` regenerated by these builds equals the committed header ignoring line endings.

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A04 L3 | #137 switching | S9 owner decision implemented and natively exercised (drain refusal, drain success with in-flight request, A->B->A reclamation). Remaining acceptance: S1-S14 matrix on an installed binary, peak memory/Job Object receipt, Linux (A12). | C5 |
| A17 L2 | #164 chart | Default hardening, rendered hardening, mutually exclusive rollout modes (no selector changes, chart 0.9.0, `docs/operations/K8S_ROLLOUT_SELECTOR_MIGRATION.md`), startup probes: render matrix and static tests PASS. Installed cluster upgrade/acceptance NOT RUN; rollout modes remain unqualified. | C5 |
| A18 L2 | S9 review notes | Speculative-draft fence bypass (`advanced` only) and same-id prior-release `release_pending` path documented, not changed. | C4 |

## A12 Linux targeted run on integrated develop (2026-12-03, owner-authorized)

Isolated qualification-only branch `qual/v1-linux-fc3487d` (orphan; one workflow, exact-branch push filter, `contents: read`, SHA-pinned actions, Rust 1.99.1, no persisted credentials, secrets or caches) checking out develop `fc3487db7d17ce66d58a958979cb7f55ce22e83a` by exact SHA on GitHub-hosted ubuntu-24.04 (kernel 7.0.0-azure). Logs with SHA256SUMS: `D:\ggcore-qual-evidence\linux-a12-20261203\`.

| Run | Result |
| --- | --- |
| 47144331473 (retained) | FAIL at feature clippy: `candle-onnx` build script needs `protoc`, absent on the runner (harness defect, mine). Passed before it: fmt, locked metadata (runtime + fuzz), mapped-custody mutation harness, seccomp journal 27/27, default lib 1221/0, default clippy. |
| 47145823622 (one corrected run; adds the same `protobuf-compiler` apt install as `rust.yml`) | **PASS, every step:** fmt; locked metadata runtime + fuzz; **mapped-custody mutation harness on the integrated tree** (public-loader FIFO and directory mutants killed, source restored, worktree clean); **switch journal under the real seccomp filter** (append OK with filter active, runtime fsync killed by SIGSYS); default lib 1221/0 (1 ignored); clippy `-D warnings` default and `onnx,gguf,ffi` all targets; feature lib 1336/0 (1 ignored); security ITs 9 + 9; chart ITs 5 + 4; fuzz crate check; source tree unchanged. |

Scope note: Linux has no staged real models, so real-model tests (GGUF/ONNX switch, journey, replay) ran only on Windows; Linux real-model and installed-package acceptance remain at C5.

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A12 L3 | Linux on the integrated tree | Targeted model-free Linux gate PASS on exact develop `fc3487d` (run 47145823622). Closes the A03 "Linux mutation on the integrated tree" and A04 "Linux journal/seccomp on integrated tree" remainders. | Closed (targeted); Linux real-model/installed at C5 |

## Consolidated checkpoint on `f20c4f3` (2026-12-03, Claude)

Integrated since develop `796ee29`:
- #137 speculative draft admission fence: ChatGPT `66740c8`, merged as `54aeab8`. Closes A18.
- #171 typed `--stdin`: ChatGPT `136545b`, merged as `098662e`. Tests added in `2af5e86`; journey step in `a8c692c`.
- GPU C3 remainder: ChatGPT `fc44d28`, merged as `7c60bb0`. It brings the receipt parser, pool-demand preflight and the device boundary. Review blockers fixed in `12d9f8a`: the ggml Metal registry name is `"MTL"`, and the file needed fmt.
- #50 selection evidence, artifact set, workload and observations: ChatGPT `1f1e494`, merged as `ae90814`. Review fixes in `c456ec9` (fmt, `ptr::addr_eq`, observable engine mismatch). 31 parser tests added in `f20c4f3`.
- Research follow-up `4568939`: library-only features relabelled; llama-cpp-2 requirement set to the locked 0.1.161.
- Regenerated `gg_core.h`: `728e194`. Constants only.

ChatGPT's #315 snapshot `18c70f4` was reviewed (issue #315) and not consumed. It fails on fmt and two over-length functions, plus four should-fixes. Waiting for the successor handoff.

Evidence: offline VM, `Run-Consolidated-Host.ps1`. Host copies with SHA256SUMS are in `D:\ggcore-qual-evidence\consolidated-f20c4f3\`.

| Gate (exact `f20c4f3`, exe `7c42349c...ee0c`) | Result |
| --- | --- |
| Locks, fmt, cargo-deny, clippy default and `onnx,gguf,ffi` | PASS |
| Library tests, `onnx,gguf,ffi`, real Qwen staged | 1354 passed / 0 failed / 1 ignored. Includes the real-model HOL tests `stalled_reader_does_not_starve_the_next_client` and `short_request_is_not_serialized_behind_a_long_stream`, cancel/deadline, held-instance release and redaction tests. |
| Library tests, default | 1239 / 0 |
| Security ITs; chart ITs | 2 + 9; 5 + 4 |
| Real-model A->B->A under drain | PASS |
| Fuzz check; release build | PASS |
| #186 replay; standalone journey | 10/10; 18/18, including `--stdin` embed and drain refusal |
| **N7 packaged stop/tail matrix** (contexts 8192 and 16384 x threads 1/2/0 x 3 reps, two daemon labels) | **266 records, 0 not ok, 0 not quiesced, 0 late or unexpected frames**. Tail wall time (p50 / p95 / max): prefill cancel 665 / 1437 / 1567 ms; prefill deadline 438 / 1321 / 1747 ms; decode cancel 116 / 224 / 224 ms; stream cancel 126 / 234 / 234 ms. Queued cancel and recovery 36/36 each. |
| **Resource reclamation probe** | PASS on all of A-E: stable PID, steady-state growth within bounds, unload lowers the working set and reload serves, output hash stable, no WER |
| **#219 Ctrl+Break graceful shutdown** (active stream plus admitted queued request) | harness exit 0; 0 orphans, 0 Application Errors, 0 access violations, 0 new dumps |
| Crash events and leftover processes (batch) | 0 / 0 |

`spawn_blocking` scan at this head: callers are in `inference_streaming.rs`, `model_ops.rs`, `transition_checks.rs`, `transition_load.rs`, `runtime_facade.rs`, `worker_admission.rs` and `worker_streaming.rs`. None contains `unsafe`, a pointer-to-integer cast or `transmute`. `worker_streaming.rs` is `#![forbid(unsafe_code)]`.

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A02 L3 | #226 P0 native acceptance on an integrated release binary | N7, reclamation, graceful shutdown, real-model suite and crash scan all PASS on exact `f20c4f3`. | Closed (native targeted); installed-package acceptance at C5 |
| A05 L3 | GPU | Source integrated through the C3 remainder plus the Metal-name fix. Native CUDA not run yet: the CUDA 12.9.1 toolkit is staged (MD5 and NVIDIA signature verified) for a VM build and RTX 5070 Ti development runs. | C3/C5 |
| A15 L3 | #50 | Evidence catalog, artifact set and workload parsers compiled and unit-tested (inside lib 1354/1239). Still missing: daemon ingestion, per-instance source binding, runtime and environment digests, a non-refusing policy. | C5 |
| A18 L2 | Speculative draft fence bypass | Fixed (`54aeab8`). Only `ReleasePending` after a separate same-id unload remains, documented. | Closed |

## Native CUDA development run on RTX 5070 Ti (2026-12-03, Claude) — DEV RUN, not gate evidence

**Setup.** The owner approved this route. NVIDIA's CUDA 12.9.1 local installer (MD5 `9475f337...` matches NVIDIA's published value; Authenticode-signed by NVIDIA Corporation) was installed toolkit-only in the offline VM: nvcc 12.9.86, cudart, cuBLAS, Thrust, NVRTC and VS integration, no driver. The VM compiled develop `3f1b85a` with `--features gguf-cuda`, Ninja and MSVC, and `CMAKE_CUDA_ARCHITECTURES=120a-real` (a development choice, not the release architecture list). Test build and release build both exited 0, in 1278 s together.

The test executables and NVIDIA's `cudart64_12`/`cublas64_12`/`cublasLt64_12` DLLs were hash-verified on the host. They ran there from Git Bash on an RTX 5070 Ti (UUID `GPU-fc02420a...`, 16303 MiB, driver 621.47) with the network on, by owner choice. The official `gguf_cuda_native_gate.py`, which requires an offline host, is **NOT RUN**. Evidence: `D:\ggcore-qual-evidence\gpu-dev-3f1b85a\` with SHA256SUMS.

| Test binary | Result |
| --- | --- |
| `gguf_cuda_qualification_test` (q1-q5 plus fixture) | 6/6 ok. 25/25 layers offloaded and KV on CUDA0. **Decode about 450 tok/s on GPU vs about 88 tok/s on CPU (about 5.1x); TTFT 7-10 ms vs 44-63 ms.** Stream cancel stopped exactly at 8 tokens and the model stayed usable. Three concurrent prepared slots matched serial output. VRAM: baseline 1390 MiB, about 2082 MiB loaded, back to 1390 MiB after drop in each of 3 cycles (aggregate device telemetry, no per-process attribution). **Greedy output diverges from CPU after a shared prefix of 32-279 characters (`parity_claim=NOT_QUALIFIED_DIFFERENT`); a tolerance needs owner approval.** |
| `gguf_cuda_oom_test` | 2/2: an oversized GPU context was refused at preflight before allocation, then a normal load worked. |
| `gguf_cuda_projection_probe_test` (`--ignored`) | 1/1: no-alloc model and context byte projections recorded; `NOT_QUALIFIED`. |
| `gguf_cuda_hidden_device_test` (`CUDA_VISIBLE_DEVICES=-1`) | 2/2: offload refused ("native GPU offload unsupported; refusing CPU fallback"); explicit CPU serving still works. |
| lib `engine::gguf::offload` units (CUDA build) | 13/13, including the device-boundary tests and the "MTL" fix. |

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A05 L3 | #224/#154 GPU | First real CUDA execution: offload, fail-closed refusals, cancellation, concurrency and VRAM return proven on hardware (dev run). Open: CPU/GPU output-parity tolerance (owner), pre-weight admission (N2 in the reconciliation review), per-process VRAM attribution, official offline gate, release CUDA architecture list, Metal. | C3/C5 |

## Build-first integrated candidate (2026-12-03, Claude)

Owner directive (build-first mode): implement and integrate all remaining v1 functionality, write tests alongside, execute nothing until the owner authorizes qualification. Candidate: `claude/v1-gpu-int` @ `950d68e`, 65 commits / 341 files over develop `808c39d`, advanced to `develop/v1.0.0` as a **non-release development line, NOT compiled and NOT qualified**. Host-only checks passed: `cargo fmt --check`; `cargo metadata --locked` (runtime and fuzz). Inventory, behaviour changes, open decisions and gaps: `docs/integration/V1_BUILD_FIRST_CANDIDATE.md`. The interrupted VM batch on `8f952f9` is marked INTERRUPTED and is not evidence.

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A19 L3 | Entire build-first candidate | Integrated without compilation; five cross-lane compile errors already found by reading and fixed (`6adf35a`); full compile/test/native/CUDA/Linux/packaging qualification pending owner authorization. | Owner-authorized qualification phase |

## Owner-authorized qualification of the build-first candidate (2026-12-03, Claude)

The owner authorized the consolidated qualification phase on develop `d56101f` ("Authorize qualification"), with fixes and re-runs until clean. Qualification found compile, lint, test-fixture and speculative-decoding defects. They are fixed on `claude/v1-gpu-int`:

- `20ce903`, `6e84892`, `3731944`: three compile-matrix passes. They cover the feature-gated imports, the engine error type in the structured worker, a missing `StreamControl.reuse_scope`, test-only gating of dead code, CUDA lock-guard lifetimes, clippy `await_holding_lock` on serial real-model tests, and `RustResult` usage fields. A cbindgen export exclusion stops BPF and crypto constants from leaking into the C header.
- `90184d3`: `include/gg_core.h` regenerated in the VM from the `3731944` ffi build.
- `56d5fc9`: two batch findings. The adaptive tests used a non-hex catalog digest fixture (`'h'`). Speculative prime decoded the prompt with a different batch split than the plain decoder, so greedy outputs diverged. Prime now prefills exactly as the plain path does.

**Compile matrix on `3731944`:** fmt, cargo-deny, clippy `-D warnings` with all targets for default, `onnx,gguf,ffi`, `python`, `gguf,advanced` and `cuda`, and the fuzz crate check all exit 0.

**Native qualification on exact `56d5fc9`.** All runs used the offline VM and one release binary, `gg-core-cli.exe` sha256 `7a4016c5...77f8`, with Qwen2.5-0.5B Q4_K_M sha256 `74a4da8c...a9db`. Host copies of the evidence, with SHA256SUMS, are in `D:\ggcore-qual-evidence\fullqual-56d5fc9-20261203\`.

| Gate | Result |
| --- | --- |
| Locks, fmt, cargo-deny, clippy default and `onnx,gguf,ffi` | PASS |
| Library tests, `onnx,gguf,ffi`, real Qwen staged | **1663 passed / 0 failed / 1 ignored**. Includes structured generation on the fixture, prefix reuse (warm equals cold, a different scope never reuses, cross-session isolation, streaming usage), held-instance release and the HOL tests. |
| Library tests, default | 1495 / 0 |
| Library tests, `gguf,advanced` | **1725 / 0 / 1 ignored**. Includes the real speculative tests: speculative output equals plain, replayed chain equals plain, draft and verify rollback, and the fenced draft falls back. |
| Security ITs; chart ITs | 2 + 9; 5 + 4 |
| FFI typed (`ffi_typed`, `ffi`, `secure_facade_typed`); FFI typed ONNX end-to-end | 39 + 8 + 4; 1 |
| clippy `python`; Python typed binding | PASS; 4/4 |
| Real-model A->B->A under drain; real-model adaptive low->high->low (Qwen 0.5B -> SmolLM2 1.7B) | PASS; PASS |
| Fuzz check; release build | PASS |
| Switch-journal archive without `--confirm` refused; with `--confirm` on empty journal | refused (expected); PASS |
| #186 replay; standalone journey | PASS (8 checks, synthetic flat-prompt scope); PASS (identity, probes, infer, concurrency, auth and path refusals, drain refusal, abort reclaim) |
| **N7 packaged stop/tail matrix** (contexts 8192/16384 x threads 1/2/0 x 3 reps, P0 off/on) | **266 records, 0 not ok, 0 not quiesced, 0 late or unexpected frames, 0 dead daemons**. Max tail wall time 1108 ms. Throughput output hash `57822580A271832B` was identical in all 36 runs. |
| **Resource reclamation probe** | PASS A-E |
| **#219 Ctrl+Break graceful shutdown** (active stream plus admitted queued request) | harness exit 0; both admitted requests drained; 0 orphans, 0 Application Errors, 0 access violations, 0 new dumps |
| **S1-S14 cold switch under drain** (same binary) | **14/14 PASS** |
| Crash events and leftover processes (batch) | 0 / 0 |

**Not covered by this run, recorded rather than hidden:**
- q8_0 KV token equivalence has unit and configuration tests only, with no real-model test.
- Structured generation is proven at engine level only. No IPC or CLI end-to-end test exists.
- Linux, packaging clean-host install, upgrade and rollback, the maturin wheel with pytest, the C example compile, Metal, and the official offline CUDA gate were not run.
- The speculative path is about 3x slower than plain in tests where the draft is the same 0.5B model, so there is no performance claim.

**CUDA on the RTX 5070 Ti. DEV RUN, not gate evidence.** The VM built `gguf-cuda,cuda,advanced` for `120a-real`, and the test and release builds exited 0. The hash-verified binaries ran on the host from Git Bash with the network on. Evidence is in `D:\ggcore-qual-evidence\gpu-dev-56d5fc9\` and `gpu-dev-a864add\`.

| Binary | `56d5fc9` | `a864add` |
| --- | --- | --- |
| `gguf_cuda_qualification_test` | 6/6 | 6/6. 25/25 layers offloaded. Decode 430-502 tok/s on GPU vs 74-98 tok/s on CPU (about 5.7x by mean; uncontrolled host, not a performance claim); TTFT 7-17 ms vs 41-64 ms. VRAM baseline 1433 MiB, 2112-2136 MiB loaded, 1420-1444 MiB after drop in each of 3 cycles (aggregate device telemetry only). Greedy parity is still `NOT_QUALIFIED_DIFFERENT`: shared prefix of 32-279 characters. |
| `cuda_allocator_native_test` (new) | 4/4 | 4/4. Covers enumeration, the allocation round trip, and refusal of over-cap, zero-size and missing-device requests without allocating. |
| `gguf_cuda_flash_attn_test` (new) | 2/2 | 2/2 |
| `gguf_cuda_oom_test`; `gguf_cuda_projection_probe_test` | 2/2; 1/1 | 2/2; 1/1 |
| `gguf_cuda_hidden_device_test` | 2/2 | **Not executed.** Smart App Control refused to launch this rebuilt binary (CodeIntegrity 3033/3077). The policy was left unchanged. `a864add` changes only `tests/gpu_test.rs`. |
| lib GPU units (`engine::cuda`, `engine::gpu`, flash-attention policy, working memory, offload, `config::gguf`) | 126/0 | 126/0 |
| `gpu_test`; `gpu_v2_test` | **15/2 FAILED**; 16/16 | **17/17**; 16/16 |

The `gpu_test` failure was a test defect. Two tests asserted that a CPU config sees no GPU, which holds only on a GPU-less host. `GpuManager` correctly reported the RTX 5070 Ti. `a864add` makes those assertions hardware-independent. On `a864add`, fmt, cargo-deny, clippy `-D warnings` for default, `cuda` and `gguf,advanced`, and the fuzz check all exit 0.

| ID / risk | Item | Status | Due |
| --- | --- | --- | --- |
| A19 L3 | Build-first candidate | Compile matrix, full library suites (1663/1495/1725, 0 failed), native P0 (N7, reclamation, shutdown), S1-S14 under drain, journey, replay and real-model switch/adaptive all PASS on exact `56d5fc9`. The CUDA dev run passes on `a864add` except the hidden-device binary, which SAC blocked. Open items: Linux, packaging clean host, wheel/pytest, C example, Metal, the official offline CUDA gate, a q8_0 real-model check, structured over IPC, and the CPU/GPU parity tolerance (owner). | C5 |
| A05 L3 | GPU | Allocator, flash attention and the pre-weight projection probe now execute on hardware (dev run). The rest of the open GPU items are unchanged. | C5 |

## ChatGPT consolidated Linux source checkpoint (2026-12-04)

Candidate `01e277086a2c9b4333b53bfa8ba0bf125f90c650`, [run 47407976500](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47407976500), artifact 15880499184: 12/15 required outcomes pass; fmt and both strict Clippy gates fail. Library executions 1539 default / 1712 onnx,gguf,ffi / 1776 gguf,advanced, zero failures, one intentionally ignored process-wide seccomp test each. Python 30/30; journal 27/27; security 18/18; chart 9/9; mapped custody mutants, locked graphs, driver-only CUDA check, fuzz compilation and source identity pass. The model fixture is a 134-byte LFS pointer; the harness did not fetch LFS or set GG_CORE_REQUIRE_REAL_MODEL. Conditional real-model cases cannot be credited as executed native inference.

Exact successor `cc6994c5d97c26ff55fecba543d66bd764df7022`, [run 47413918733](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47413918733), artifact 15882109942: 4/4 required outcomes pass (fmt, both strict all-target Clippy configurations and source identity). Changes are the 62 recorded rustfmt hunks and a test-only import guard. Behavioral evidence remains at its tested predecessor. No release GO or native GPU qualification.

**Independent review packet (HOLD):** exact source candidate `cc6994c` vs `bfb05ca363ad6b2dd83ebd30a2652f0829194396`, 17 commits/55 paths, zero behind. Review per-device tensor placement against pinned native implementation, conservative staging/context charge and identity drift; scratch reservation lifetime and prepared verifier; four-lane queue barriers, dispatch lifetime, deadlines, cancellation and deferred pressure; existing Razor limits and all #224 successor differences. Require independently attributable findings, exact candidate, scoped verdict and disposition of any material defects before development admission. Author-side source inspection and deterministic tooling do not constitute independent review. A05/A12/A19 remain open for applicable native and exact release evidence; #112 compatibility decisions, installed packaging, real models, and #161 release authority remain unchanged. No additional hosted allocation or Claude execution authorized by this documentation.
