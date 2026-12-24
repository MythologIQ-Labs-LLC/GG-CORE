# GG-CORE Roadmap

**Qualification checkpoint: 2026-11-05.** `0.10.0-rc.1` at `main@d55ba50a` passed Rust, CodeQL and packaged Linux/Windows/macOS GGUF inference. **As of this checkpoint, no public tag existed**; see [Releases](https://github.com/MythologIQ-Labs-LLC/GG-CORE/releases) for current publication status. Owner-controlled publication [#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130), performance [#136](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/136) and switching [#137](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/137) remain distinct.
**Product:** GG-CORE (Greatest Good - Contained Offline Restricted Execution) is a local CPU inference runtime with authenticated IPC, not a plugin or external inference router. Security containment varies by platform; see `SECURITY.md`.

This roadmap is rebuilt from code, green CI, `docs/FEATURE_INDEX.md`,
`docs/archive/governance-legacy/BACKLOG.md`, CHANGELOG, and open issues (per issue #107). Each item
carries its real maturity. Four maturity levels are used:

- **Shipped** — on `main`, exercised by CI.
- **Shipped (conditional)** — real, but gated on a feature flag, platform,
  or local model availability.
- **Library-only** — implemented and tested as code, not yet wired into the
  serving daemon.
- **Planned** — tracked work, not yet built.

---

## Shipped (v0.9.0 line)

### Core runtime
- Secure inference façade: `Runtime::infer` / `infer_stream` is the sole
  external inference path (ingress injection scan → inference → egress PII
  sanitization); the raw engine is `pub(crate)`.
- IPC server (Unix sockets / Windows named pipes), length-prefixed framing,
  authenticated sessions, connection pooling, graceful drain.
- Standalone model bootstrap (issue #106): `serve --model <path>
  [--model-id <id>]` preload (fail-loud), `GG_CORE_PRELOAD_MODELS` env,
  authenticated IPC `model_load/unload`, CLI `models load/unload/list
  [--json]`, readiness gated on a loaded model.
- Scheduler: priority queue + batching + cancellation; degraded-mode policy
  (context reduction under resource pressure instead of hard failure).
- Memory governance: pool, per-call/total/concurrency limits, prompt cache
  (O(n) prefix hashing).
- Model lifecycle: atomic load/unload via `ModelLifecycle`, registry with
  versioning/search/persistence, manifest-driven backend dispatch.

### Backends
- **GGUF (feature `gguf`)**: llama-cpp-2-backed generation + streaming, CPU;
  evidence model: Qwen2.5-0.5B-Instruct Q4_K_M (fixture-gated e2e).
- **ONNX (feature `onnx`)**: real embedding inference (masked mean pooling,
  L2-norm, batch) + classifier via candle-onnx; WordPiece tokenizer offline;
  served end-to-end through manifest dispatch.

### Security (serving path)
- Prompt-injection detection/blocking (55+5+5 patterns, zero-width strip).
- PII detection/redaction (13 types, NFKC); streaming egress sanitizer with
  holdback (raw tokens never leave the runtime).
- Path confinement for model loads; NUL/traversal rejection.
- 85-test penetration suite (auth, boundaries, crypto, IPC fuzzing) in CI.
- See `SECURITY.md` for the full honest maturity table, including what is
  library-only.

### Consumable surfaces
- Embedded Rust (`gg-core` crate), C FFI (cdylib + generated `gg_core.h`),
  Python (PyO3 0.29, abi3), raw IPC protocol, standalone daemon + CLI.

### Engineering infrastructure
- CI: fmt + clippy `-D warnings` on 3 OSes; feature matrix (gguf/onnx/ffi/
  python/advanced); full test suite on 3 OSes; CI-safe bench set with a
  run-over-run perf regression gate; CodeQL; `cargo-deny` supply-chain gate;
  Dependabot (grouped RustCrypto/candle updates).
- Release pipeline: tag-triggered verify → 3-platform artifact build
  (binary + cdylib + header, SHA-256 checksums) → GitHub Release with
  CHANGELOG notes. The pipeline was introduced during the 0.9.0 source line, but **no `v0.9.0` tag or GitHub Release was present on 2026-11-05**; see [Releases](https://github.com/MythologIQ-Labs-LLC/GG-CORE/releases).
- Governance: QoreLogic Merkle-chained ledger (archived 2026-12-17 when the
  repository moved to Qortara Logic), FEATURE_INDEX (63+ verified
  rows), reconciled BACKLOG.

### Advanced (feature `advanced`, off by default)
- Adaptive speculative decoding (sole executor — the earlier v1/v2
  implementations are retired), KV-cache reuse across draft/verify steps,
  prompt-lookup drafting, speculative telemetry in `status`. Correctness is
  proven token-identical to single-model greedy. **Wall-clock speedup is a
  GPU/batch phenomenon and is not demonstrable on CPU** — the >1× demo is
  deferred to a GPU host (B-21e).

## Shipped (conditional) — read the caveats

- **Platform support**: Linux/macOS/Windows are CI-verified for build, lint,
  and tests. No Docker image or Kubernetes deployment is CI-verified.
- **Model compatibility**: claims are limited to the models actually
  exercised (Qwen2.5-0.5B GGUF; all-MiniLM-L6-v2 ONNX embeddings). Other
  models are *expected* to work via llama.cpp/candle but are untested here.
- **Platform containment (serving daemon):** Linux seccomp is enabled before accepting IPC. Windows Job Objects limit process/resources but not filesystem or network authority; macOS has no daemon OS sandbox. This behavior is **wired and packaged-qualified**, not library-only. See `SECURITY.md` and #130.

## Library-only (exists, tested, NOT wired into the daemon)

These were previously listed as "complete"; that overstated them:
- **Model encryption** (AES-256-GCM stack): the load path never decrypts.
- **Paged KV attention** (`memory/paged.rs`): no live caller on the serving
  path.
- **MoE** (router/combiner/executor), **A/B testing** (traffic splitting,
  variant metrics), **deployment automation** (canary; blue-green exists
  only in tests): libraries without production call sites.
- **SIMD tokenizer v2**: compiled under `advanced`, unused by the pipeline.

## Explicitly not real yet (previously claimed complete — corrected)

- **GPU execution**: CUDA/Metal modules do device *detection* only. GPU
  memory allocators are bookkeeping mocks (TODOs in `gpu_allocator.rs`);
  flash-attention kernels return fail-loud "not implemented"; multi-GPU
  paths are simulated; the GGUF backend runs CPU-only (`n_gpu_layers: 0`).
- **llama.cpp comparative benchmarks / GPU-vs-CPU benchmarks**: do not
  exist (the GPU bench exercises the mock allocator).

## Planned: v1.0.0

*Updated 2026-12-22.* v1.0.0 is the next release target. Its scope is frozen by the #160 platform and model matrix and owner decisions D1–D8; its acceptance is the approved gate specification [docs/release/V1_MILESTONE_GATES.md](docs/release/V1_MILESTONE_GATES.md) (milestones M0–M7) with the [#161](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161) finish list as the GO/NO-GO contract. No gate has passed on the candidate source. Tags and releases stay behind the owner gate ([#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130)).

The earlier backend capability epic is settled as a decision, not as code: [ADR-008](docs/architecture/ADR-008-BACKEND-CAPABILITY-CONTRACT-AND-BITNET.md) is accepted ([#48](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/48) decided, [#51](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/51) not planned), and capability-driven selection ([#50](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/50)) remains v1 work.

## After v1.0.0

Nothing in this section is a v1.0.0 blocker, a commitment or a qualified capability. Each item needs its own owner admission, its own evidence on the source that ships it, and a separate review before any claim is made. The order is a recommendation; the owner decides.

**Rules that carry over from v1**

- Offline, IPC-only, no automatic model acquisition and no automatic backend adoption.
- A capability is advertised only with a receipt from an installed package on the named platform.
- A dependency or source enters only through the source-admission policy (`unknown-git = "deny"` stays).
- Research may end in a substantiated negative finding. That is a valid result.

### Phase 1 · v1.0.x maintenance (no new capability)

| Work | Tracking | State today |
| --- | --- | --- |
| Dependency advisories, `cargo-deny`, MSRV 1.97 | CI | Running |
| Refresh of the pinned `llama-cpp-2` / llama.cpp revision, with requalification of every affected cell | none yet | Not started; each refresh invalidates signed evidence |
| Defects found by consumers of v1.0.0 | per issue | n/a |
| Containment gaps accepted for v1 (Windows network/filesystem authority, macOS daemon sandbox), if the owner accepts them as limitations (OD-10) | SECURITY.md | Limitation documented; no design |

### Phase 2 · Capabilities with code but no qualification

These exist as feature-gated or library code. Whether each is proven for v1 or deferred is the owner's per-item disposition under D7 (gate M4.3, open decision OD-4). An item the owner defers lands here; an item the owner keeps in v1 does not.

| Capability | State today | First evidence needed |
| --- | --- | --- |
| Speculative decoding speed-up | Token-identical to greedy; no wall-clock gain shown | Matched GPU run against single-model decoding ([brief](docs/research/research-brief-speculative-decoding-draft-model-2026-12-09.md)) |
| Multi-GPU, flash attention | Simulated or fail-loud | A real kernel and a hardware cell |
| Paged KV, SIMD tokenizer | Library-only, no serving-path caller | Wiring plus parity against the current path |
| Model encryption at load | Library-only; the load path never decrypts | Key-handling design and threat-model review first |
| MoE router, A/B and rollout modes | Library-only | A consumer need; otherwise candidates for removal |

### Phase 3 · Further model targets

| Target | Tracking | State today |
| --- | --- | --- |
| Mistral 5 Nano (NemoChonks) as the second hybrid-attention MoE architecture after Qwen4; Flash stays a deferred server-class target | [#332](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/332) | Source review only; NOT RUN |
| Muse Glimmer 1.5 30B suitability on a 16 GiB GPU host | [#335](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/335) | Source review only; NOT RUN |

Both reuse the fit baseline ([#156](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/156)), CPU/GPU parity ([#154](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/154)) and admission work ([#50](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/50), [#137](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/137)) that v1 must finish first. Neither model is supported until it has its own receipts.

### Phase 4 · Execution and backend research

| Question | Tracking | State today | Decision it feeds |
| --- | --- | --- | --- |
| Does a ternary GGUF through the existing loader work and pay off (ADR-008 Lane A)? | ADR-008 | Not run. The pinned llama.cpp references the ternary types in its CPU, Vulkan, Metal and SYCL code, not CUDA or OpenCL | Whether a separate adapter (Lane B) is ever justified |
| Do PolyStrata/Strata residency techniques beat matched llama.cpp and GG-CORE on identical weights? | [#289](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/289) | Sources pinned; candidates never executed | Per-technique adopt, experiment, reject or defer |
| Does inference-time recirculation improve reasoning at acceptable cost? | [#333](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/333) | Paper review only | Bounded experiment or decline |
| What does selective context save inside the runtime (tokens, prefill, KV residency)? | [#321](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/321) | Needs matched fixtures from the consumer | Guidance to consumers; no runtime feature implied |
| Does offline replay add anything over the D6 rollback checker? | [#336](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/336) | Run on synthetic records only; the issue's own steps against real D6 evidence are NOT RUN | Adopt offline, defer or decline |
| Is `hologram-compute` worth evaluating? | none | Never evaluated. [#196](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/196) closed because its pinned source could not be recovered | Needs a new owner-opened question |

### Phase 5 · Assurance

Independent security audit, then any certification work (SOC 2, FIPS validation; today there are power-on self-tests only and no certification) and multi-tenant isolation. None is claimed today.

### Entry and exit for each item

1. Owner admits the item and names its scope and stop condition.
2. Work happens on a branch with its own evidence directory; signed evidence is never reused across runtime changes.
3. A reviewer separate from the author checks the result.
4. The item ends as shipped with receipts, deferred with a reason, or declined with a negative finding.

## Release history and source milestones (check published tags)

| Version | Date | Notes |
| --- | --- | --- |
| **0.9.0** | 2026-10-05 source history; not currently tagged | Standalone bootstrap, security suite and supply-chain gate. The `v0.9.0` tag and GitHub Release were absent at the 2026-11-05 check; not an available published binary. |
| 0.8.2 | 2026-07-27 | Security & dependency hardening (tagged; predates the release pipeline) |
| 0.8.0/0.8.1 | 2026-02 | GG-CORE naming, hardening |
| 0.7.0 | 2026-02-19 | Streaming inference (tagged) |
| ≤ 0.6.x | 2026-02 | Early development line (0.6.5 tagged) |
| **0.10.0-rc.1** | **Qualified candidate; unpublished** | CPU GGUF, authenticated local IPC, scoped platform confinement and real packaged inference; exact final tag requires #130 owner GO |
| 1.0.0 | Planned | Scope: #160 matrix and D1–D8. Acceptance: [V1_MILESTONE_GATES.md](docs/release/V1_MILESTONE_GATES.md) |

## Contributing

See `CLA.md`. The immediate priority is the release gate above, not expanding supported features. Later GPU/adapter work, API distribution and examples belong in separately reviewed milestones.

---

Copyright 2024-2026 GG-CORE Contributors
Licensed under the Apache License, Version 2.0
