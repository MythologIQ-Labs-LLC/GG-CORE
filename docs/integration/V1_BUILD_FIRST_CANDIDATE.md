# GG-CORE v1.0.0 build-first integrated candidate and qualification inventory

**Status (2026-12-04): QUALIFICATION RUN, owner-authorized.** The candidate was
fixed during qualification (`20ce903`..`a864add`). Compile matrix, full library suites,
native P0 (N7, reclamation, shutdown), S1-S14 under drain, journey, replay and real-model
switch/adaptive PASS on exact `56d5fc9`; CUDA dev run on the RTX 5070 Ti passes on
`a864add` except one binary blocked by Smart App Control. Results and the items still not
run (Linux, packaging clean host, wheel/pytest, C example, Metal, official offline CUDA
gate, q8_0 real-model, structured over IPC, CPU/GPU parity tolerance) are in
`V1_ACCELERATED_ASSURANCE.md`. Not a release; no tag.

Original build-first status: **INTEGRATED, NOT COMPILED, NOT QUALIFIED.** Assembled under the owner's
build-first directive (2026-12-03): implement and integrate first, write tests
alongside, execute nothing until the owner authorizes the qualification phase.
No VM work, test runs, GPU runs or hosted CI were performed for any change listed
here. Host-only checks passed on the candidate: `cargo fmt --check`, and
`cargo metadata --locked` for `core-runtime` and `core-runtime/fuzz`.

Last qualified state for comparison: develop `808c39d` (consolidated native
checkpoint on `f20c4f3`: lib 1354/0, N7 matrix, reclamation, graceful shutdown,
journey 18/18, S1-S14 under drain; first CUDA dev run on RTX 5070 Ti).
A partial batch on `8698b63` (#171 bindings + #50 custody increment 1) passed
every step before build-first mode; the batch on `8f952f9` was interrupted by the
owner and is not evidence.

## What the candidate adds (since `808c39d`)

| Area | Implementation (lane) | Issue/PR |
| --- | --- | --- |
| Maintenance | main `07b0e9f` merged (#316 sha2 0.11.3, #319); metrics 0.22 -> 0.24.6 with name/label regression tests | #316 #319 #317 |
| Adaptive selection | per-instance custody binding; artifact-set binding + recovery re-binding; pinned switch targets; bounded-hash race seam; intermediate reparse-point refusal; runtime + environment identity (incl. CUDA driver version, loaded native module digests); live-identity evidence matching; operator-only adaptive tiers (queue-depth controller, dwell/cooldown/budget, drain-first coordinator, pinned digests); read-only adaptive status | #50 #137 |
| Typed interop | secure typed facade; C `core_embed`/`core_embed_batch`/`core_classify`; Python `embed`/`classify`; Python module-name fix; C-language cbindgen config + C example | #171 #112 |
| CUDA | cudarc 0.19.10 port (review fixes, no build-time nvcc, System32-only nvcuda, cached probe); shared GPU admission; real `CudaGpuAllocator`; flash attention via llama.cpp policy (`GG_CORE_FLASH_ATTN`); pre-weight VRAM projection; MoE expert host placement (`GG_CORE_MOE_EXPERTS`); pinned release CUDA archs | #224 #318 #154 |
| Metal | native Metal allocator (shared ledger/gate), `metal.rs` u64 fixes; uncompiled, needs Apple hardware | #224 |
| Structured inference | ChatGPT `ea65f32` + every review fix (grammar, byte consistency, try_accept, Razor, tests, protocol docs); data-only tool intent | #315 |
| Usage accounting | prompt/completion tokens + finish_reason on unary, stream completion, CLI `--json`, FFI `core_infer_with_usage`, Python | #112 |
| Artifact pins over IPC | `--artifact-manifest/--artifact-sha256` on load and switch, checked before weights load | #50 |
| Inference optimizations | per-session prefix KV reuse (`GG_CORE_PREFIX_CACHE`, keyed session scope), q8_0 KV (`GG_CORE_KV_TYPE`), operator draft speculation on leased slots (`GG_CORE_SPECULATIVE`; `mtp` refused) | #160 |
| Packaging | offline package build, verified install with atomic current pointer, rollback, state recovery (Windows + Linux), systemd hardening template, K8s IPC-only and offline install docs | #161 #164 |
| Compile-risk fixes | five cross-lane compile errors found by reading and fixed (`6adf35a`) | — |

## Qualification inventory (owner authorization required)

Nothing below has run against this candidate. Ordered roughly by dependency.

1. **Compile matrix (offline VM):** `cargo clippy --all-targets -D warnings` for default, `onnx,gguf,ffi`, `python`, `cuda`, `gguf-cuda,cuda,advanced`; `cargo deny --frozen check`; fuzz crate check; regenerate and FFI-review `include/gg_core.h` (now C language).
2. **Library and integration tests:** default and `onnx,gguf,ffi` lib suites with real Qwen staged; security, chart, FFI typed (incl. ONNX end-to-end), python binding, public contract; new structured, adaptive, custody, prefix-reuse, usage, packaging-unit tests.
3. **Native targeted (Windows VM, same release binary):** standalone journey; #186 replay; S1-S14 under drain; N7 matrix; reclamation A-E; graceful shutdown; real-model A->B->A; real-model adaptive low->high->low (Qwen 0.5B -> SmolLM2 1.7B) with release accounting; structured generation end-to-end over IPC/CLI; prefix reuse warm==cold and cross-session isolation; q8_0 and speculation token-equivalence.
4. **CUDA (RTX 5070 Ti, VM-built binaries):** qualification/OOM/hidden-device/projection suites; `cuda_allocator_native_test`; flash-attention auto/on/off; pre-weight projection refusal; MoE CPU experts (needs an MoE GGUF); official offline `gguf_cuda_native_gate.py`; CPU/GPU parity tolerance (owner decision).
5. **Linux (owner-authorized allocation):** targeted gate incl. seccomp journal with the new boot identity (uname/readlink before the filter), packaging scripts.
6. **Packaging:** clean-host install/upgrade/rollback on Windows and Linux; signed release build per the company signing standard.
7. **Metal:** Apple hardware run of the Metal allocator (not available on the current hosts).
8. **Python/C consumers:** maturin wheel build; pytest with MiniLM/DistilBERT; C example compiled against the regenerated header.

## Known behaviour changes to review

- `serve` refuses to start on an invalid `GG_CORE_ADAPTIVE_POLICY`.
- C++ FFI callers: `CoreErrorCode::Ok` becomes `CoreErrorCode_Ok` (C header).
- Environment identity schema 2 changes every host's `environment_sha256`.
- Pre-weight projection may refuse tight partial-offload loads; boot hashes loaded CUDA libraries.
- `GG_CORE_SPECULATIVE` also applies to embedded hosts; speculation bypasses the per-request memory budget (pre-reserved slots).
- `models load` refuses unknown flags (previously ignored).

## Owner decisions open

#112/#268 compatibility; #184 item 6 (standalone acceptance instead of the CoreForge UI); #186 provenance-aware mitigation; #160 exclusions (bitnet.cpp adapter, Hologram, ONNX generation); CPU/GPU output-parity tolerance; "tool intent" wording vs CLAUDE.md; Windows service host (the CLI does not implement the SCM protocol).

## Remaining implementation gaps (known, not hidden)

MTP speculation and streaming speculation; adaptive latency/task-class signals; GPU staging term in `admit_context`/`preflight_pool`; multi-GPU per-device split; environment identity for modules loaded after boot; real evidence catalogs (current adaptive real test uses synthetic records); Razor debt in pre-existing oversized files (`handler.rs`, `server.rs`, `main.rs`, `runtime_init.rs`, `build.rs`, `public_contract_v1_test.rs`, `handle_inference_scoped`).
