# v1.0.0 milestone gates: stop/go and rollback

**Status: APPROVED by the owner on 2026-12-22 as the #155 milestone specification, with the #161 finish list as the GO/NO-GO contract (OD-1). Approval fixes the gates; it passes none of them. No gate below has passed on the candidate source.**
Drafted 2026-12-22 against `int/convergence-wave1` `1cc32d00` (candidate line `int/d1-d8-convergence` `302445ec`); the wave-1 line has moved since, and M0.2 fixes the head that counts. Agent-written and owner-approved: not independent acceptance (AGENT_PRINCIPAL_NOT_ESTABLISHED).

This page is the per-milestone specification asked for by [#155](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/155), [#149](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/149) and [#157](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/157), and blocker 12 of the [#161 convergence record](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161#issuecomment-7924575344). It invents no gate and no threshold. Every gate cites an owner decision, an issue criterion or a contract. Anything without a source is in [Open owner decisions](#open-owner-decisions).

It grants no merge, tag, signing or release authority. Tags and releases stay behind the owner gate ([#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130), [#161](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161)). Milestones are internal checkpoints, not partial release candidates ([#157 directive](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/157#issuecomment-6689917293)).

## Sources

| Key | Decision or contract |
| --- | --- |
| D1, D4, D5 | [Retention exception, source admission, truncated replies](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/289#issuecomment-7924389124) |
| D2 | [Quiescence limits](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/184#issuecomment-7924408344) |
| D3 | [Fail-closed history screening](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/186#issuecomment-7924408994) |
| D6 | [Low → high → low scope](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/50#issuecomment-7924402042), [reclamation boundary](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/137#issuecomment-7924441941) |
| D7 | [Support classifications](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160#issuecomment-7924410364) |
| D8 | [Internal sequence](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/155#issuecomment-7924409709) |
| MATRIX | [#160 capability commitment matrix](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160#issuecomment-7925360120): 22 minimum cells, fixtures G1–G4, E, C |
| Q152 | [#152 Q1–Q4](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/152#issuecomment-6677707728): evidence ladder, security parity, measurement, release governance |
| Q150 | [#150 Q1–Q4](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/150#issuecomment-6674758638): quality floor first, host authority, hard constraints |
| S153 | [#153 cold-switch policy](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/153#issuecomment-6879971853) with the [DrainBeforeUnload amendment](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/137#issuecomment-7366826628) |
| Q159 | [#159 Q2](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/159#issuecomment-6747033822): IPC only, no HTTP |
| R161 | [#161 issue body](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161) (non-waivable gates) and its [convergence record](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161#issuecomment-7924575344) (finish list F1–F8, blockers B1–B15) |
| K164 | [K8S_ACCEPTANCE_MATRIX.md](../operations/K8S_ACCEPTANCE_MATRIX.md) |
| ACC | [V1_ACCELERATED_DELIVERY.md](../integration/V1_ACCELERATED_DELIVERY.md) stop rules |

## Rules for every milestone

1. **Evidence ladder (Q152 Q1).** A gate passes only on real-model, packaged evidence at an exact source SHA, binary hash, model hash, OS, driver and security configuration. Source review and in-tree tests do not pass an installed gate. D7 labels are applied to the evidence that exists, never to intent.
2. **Evidence does not transfer across source or dependency changes** (R161 F4, reconciliation note). Earlier receipts count only for unchanged, applicable scope. Final acceptance uses one complete source and artifact set (R161 F8), so every milestone gate is re-established on the M7 candidate.
3. **Security parity (Q152 Q2, Q150 Q4).** Authenticated IPC, path confinement, ingress and egress screening, resource limits and fail-closed behaviour hold on every path. No gate may be met by turning a defence off.
4. **No invented numbers (Q150 Q1, Q152 Q3).** Where the owner has set no threshold, the gate records the measurement and stays REVIEW.
5. **Result states.** PASS, REVIEW (ambiguous or awaiting a decision; D2: "Ambiguity remains REVIEW"), BLOCKED (a prerequisite is missing), NOT RUN, FAIL. Unknown, stale, skipped and cancelled are not PASS (ACC).
6. **Who decides.** The owner gives each milestone its GO or NO-GO (Q152 Q4). Any participant may stop work. The integrator records evidence. An independent reviewer named by the owner verifies it. Agent review is never independent acceptance.
7. **General stop conditions (ACC).** Stop dependent work on a failed safety invariant, a broken build on the candidate line, unauthorized scope, lost evidence, an unexpected release trigger or an unresolved ownership conflict. Preserve the failure record; do not rerun until it passes.
8. **Rollback, general.** Source rolls back to the SHA recorded at the previous milestone GO on `int/d1-d8-convergence`. Until a milestone has passed, that is `302445ec`. The published fallback for installed use is always `v0.10.0-rc.1` (`fd9ee795`), which is never modified. Failed candidates are superseded by a new SHA, never rewritten (Q152 Q4). Installed rollback follows [RELEASE_SUPPORT_AND_MAINTENANCE.md](../RELEASE_SUPPORT_AND_MAINTENANCE.md) and [OFFLINE_INSTALL_AND_ROLLBACK.md](../operations/OFFLINE_INSTALL_AND_ROLLBACK.md).

### Existing rollback points

| Point | Identity | Use |
| --- | --- | --- |
| Published RC1 | tag `v0.10.0-rc.1` → `fd9ee79574dfca8ba860b2e579bbce5555f0c6b0` | Installed fallback at every milestone |
| Protected main | `main` `73409379` | Docs, governance and the SIGTERM fix |
| Candidate line | `int/d1-d8-convergence` `302445ec` (runtime source unchanged since `d87ace5f`) | Source rollback before M1 |
| Wave 1 | `int/convergence-wave1` `1cc32d00` | Scripts, tests and docs staged on the candidate |
| Development line | `develop/v1.0.0` `1b3fb714` | Pre-convergence source |
| Delivery line | `int/289-delivery` `e06a28db` | Pre-convergence delivery source |
| Bounded-cancel checkpoint | `fix/n7-bounded-cancel-20261110-no-ci` `55d9fd0e` | Restores the earlier prefill split (see release support page) |

## M0 · Preconditions for all milestones

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M0.1 | This specification approved by the owner | #155 output; R161 B12 | [Owner decision record on #155](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/155#issuecomment-7970707930) (2026-12-22). Recorded; the page is not yet on the target branch | B12 |
| M0.2 | One integration SHA: `main` docs and governance, wave 1 and the fuzz lock merged; locked metadata and build check | R161 F2, B1 | Merge commit on the candidate line; `cargo metadata --locked` and locked build log | B1 |
| M0.3 | Version on the 1.0.0 line | R161 B2; #157 version directive | Version commit; `gg-core-cli version --json` from the build | B2 |
| M0.4 | D4 independent source, security and licence review of the pinned binding; cargo-deny green with no broad Git exception | D4; R161 F2, B3 | [AI source review, accepted by the owner on 2026-12-22](D4_ENGINE_SOURCE_REVIEW.md); `cargo deny --frozen check` log; `scripts/qualification/d4_native_source.py` receipt | B3 |

Stop: any M0 gate not PASS blocks every native run that is meant to count. Rollback: `302445ec`. Decides: owner (M0.1, M0.3, M0.4 admission); integrator performs M0.2.

## M1 · Dependable everyday local inference

Entry: M0 PASS. A locked build of the M0 SHA for Windows x64 CPU (D7: Windows first).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M1.1 | Signed converged CPU and CUDA builds; `signtool verify /pa` passes with signer `MythologIQ Labs, LLC` | R161 B4; Q152 Q4; #161 clean-Windows gate 1 | Signature verification log; package manifest with Authenticode status | B4 |
| M1.2 | Clean Windows start with only the packaged runtime dependencies; cold `version --json` and real inference | #161 clean-Windows gate 1 (#162) | Clean-image install log; import-closure listing | B15 (recheck) |
| M1.3 | ≥8 simultaneous authenticated pipe clients plus burst: connection or explicit bounded refusal, no OS error 231 | #161 clean-Windows gate 2 (#163) | Installed pipe-burst receipt | B15 (recheck) |
| M1.4 | GGUF generation and streaming with G1, G2, G3 on Windows x64 CPU; model-correct chat templates | MATRIX; #161 model-agnostic gate | `standalone_journey.py` receipt per fixture with model hashes | F3, F4 |
| M1.5 | History screening: benign history allowed, high-severity refused even when quoted, next legitimate request succeeds; ordinary and streaming | D3; R161 F3 | `history_replay.py` receipt on the installed build; independent acceptance | F3, F4 |
| M1.6 | Truncated replies: partial output shown with limit warning; on `finish_reason=length` prior history unchanged, incomplete exchange excluded; four named cases | D5 | Installed chat receipt covering the four D5 cases | F3, F4 |
| M1.7 | Offline install and model import; unsupported formats, false capabilities, path and symlink attacks fail closed | #161 model-agnostic gate; MATRIX | Install log; negative-case receipt | F3, F4 |

Stop: any FAIL in M1.2–M1.7, or a security-parity regression. M1.1 unsigned is BLOCKED, not FAIL (see OD-7). Rollback: source to the M0 SHA; installed to `v0.10.0-rc.1`. Decides: owner.

## M2 · Cancellation, recovery and resource reclamation

Entry: M1 GO. D2 harness prerequisites closed ([#184 record](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/184)). A quiet host.

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M2.1 | Prefill Stop and deadline: p95 ≤1000 ms, max ≤1500 ms | D2 | `n7_d2_screen.py` report per cell | B7 |
| M2.2 | Decode and streaming Stop: p95 ≤300 ms, max ≤500 ms | D2 | Same | B7 |
| M2.3 | Queued cancellation runs zero backend work for that request; unrelated work continues | D2 | Same | B7 |
| M2.4 | ≥30 valid observations per scenario per cell; contexts 8192 and 16384 and each worker configuration judged separately; failures retained; sampling resolution reported; no pooling | D2 | Per-cell result files with observation counts | B7 |
| M2.5 | Single terminal frame, no late frames, admission release and confirmed CPU quiescence | D2; R161 F3 | Stop-stage trace and observer receipts | B7 |
| M2.6 | Retention monitored on later cycles for renewed growth, failed reclamation and degraded recovery | D1 | Endurance receipt on the candidate build (`qwen4_endurance.py`) | D1 |

Stop: any D2 limit exceeded in any cell; a late frame; growth beyond what D1 accepted. D1 is a monitored local-development exception on one configuration and does not pass M2.6 for production (D1: "No production or cross-binary inference"). Rollback: M1 SHA; for the prefill split, `55d9fd0e` or RC1. Decides: owner.

## M3 · Adaptive hardware and model selection

Entry: M2 GO. Policy-tier identity concern resolved by audited review (R161 F5). GPU harness code and a per-process VRAM sampler exist (R161 B9).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M3.1 | Real low → high → low through the secured runtime with quality and resource checks, downshift, physical reclamation and failed-transition recovery; simulated routing does not count | D6 | `adaptive_native.py` receipt; `d6_recheck.py` screen CONSISTENT | B9 |
| M3.2 | Cold A→B→A across GGUF families and supported GGUF↔ONNX: drain, no warm overlap, hash-verified rollback, `ready` only after a real probe, operation-status reconciliation | S153; #161 model-agnostic gate; R161 F5 | `cold_switch_native.py` receipt; [V1_STANDALONE_SWITCH_ACCEPTANCE.md](../integration/V1_STANDALONE_SWITCH_ACCEPTANCE.md) cases | B9 |
| M3.3 | Physical CPU and GPU time series, Job Object peaks, isolation, reclamation and recovery after failure; per-process VRAM | D1/D6 boundary; R161 B9 | Sampler series (`job_memory_sampler.ps1`); `gpu_receipt.py` | B9 |
| M3.4 | CPU baseline and model-fit receipts on one exact build and a quiet host | [#156](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/156); R161 F6, B8 | Six-fixture baseline bundle with SHA256SUMS | B8 |
| M3.5 | CUDA runs matched to the M3.4 baseline; CPU/GPU parity judged against the owner tolerance; no CPU fallback counted as accelerator success | [#154](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/154); MATRIX; R161 B8 | `gguf_cuda_native_gate.py` receipt; [BACKEND_EVIDENCE_MATRIX.md](../performance/BACKEND_EVIDENCE_MATRIX.md) | B8 |

Stop: a switch reported successful without a ready probe; unreclaimed memory after failure; accelerator "success" that ran on CPU; M3.5 with no tolerance set stays REVIEW (OD-2). Rollback: M2 SHA. D1 permits monitored local use only. Decides: owner.

## M4 · Multi-backend and model compatibility

Entry: M3 GO. Pinned ONNX fixtures E and C re-staged with committed pins (R161 B5).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M4.1 | Typed authenticated ONNX embeddings and classification end to end; oversized batch refusal and recovery | [#171](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/171); #161 model-agnostic gate; R161 F4 | `typed_onnx_packaged_acceptance.py --stress` receipt | B5 |
| M4.2 | Schema-constrained generation and data-only tool intent on Qwen and two non-Qwen families | [#315](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/315); MATRIX | `structured_cli_gate.py` receipt per family | B5 |
| M4.3 | Each advanced path (multi-GPU, flash attention, SIMD, paged KV and prompt reuse, speculation, encrypted loading, experimental scheduling, A/B and rollout modes) individually proven or given an explicit owner disposition | MATRIX; R161 F1, B13 | Owner disposition record per item, or a receipt per proven item | B13 |
| M4.4 | #48, #51, #196 itemised under D7; capability-driven selection retained; no automatic backend adoption | R161 scope decisions, B13; MATRIX | Owner disposition records of 2026-12-22: #48 decided (ADR-008 accepted), #51 not planned, #196 rejected. Disposition made; selection behaviour is still unproven (M3.1, #50) | B13 |

Stop: a capability advertised without a receipt; any backend adopted without disposition. M4.3 is an owner decision and stays BLOCKED until made (OD-4); the M4.4 dispositions were made on 2026-12-22. Rollback: M3 SHA. Decides: owner.

## M5 · SDK, embedded and standalone consumer qualification

Entry: M4 GO. Owner disposition on the supported public surface ([#112 record](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112#issuecomment-7961214468)).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M5.1 | #112 platform matrix, 31 cases, Windows 11 / Ubuntu 24.04 / macOS 15; CLI, IPC, Rust, C, Python | [#112](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112); MATRIX; R161 B6 | `conformance_receipts.py --platform-matrix`: 31 of 31 with receipts | B6 |
| M5.2 | Version and feature negotiation; backward-compatible conformance | #161 long-lived stability gate; R161 F7 | Negotiation and conformance receipts | B6 |
| M5.3 | Standalone journey with no other product installed: install, import, select, infer, stream, structured output, switch, cancel, recover, restart, upgrade, rollback, negative paths | #161 standalone journeys | `standalone_journey.py` and `journey_typed.py` receipts | B6 |

Stop: any consumer surface that needs an undisclosed breaking change; a case passing only in-tree. Rollback: M4 SHA. Decides: owner.

## M6 · Cross-platform and deployment qualification

Entry: M5 GO. Linux host, macOS Apple Silicon hardware and a cluster available. Containment disposition per claimed platform made (OD-10).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M6.1 | Ubuntu 24.04 x64 CPU cells G1 G2 G3 E C and CUDA cells G1 G4 | MATRIX; R161 B11 | Per-cell receipt with device, driver and hashes | B11 |
| M6.2 | macOS 15 arm64 CPU cells G1 G2 G3 E C and Metal cells G1 G2 G3 | MATRIX; R161 B11 | Same | B11 |
| M6.3 | Windows CUDA cells G1 G4 on the reference workstation | MATRIX; D7 | Same | B11 |
| M6.4 | SIGTERM end-to-end drain under default seccomp | R161 B10; K164 | Linux drain receipt | B10 |
| M6.5 | Installed Kubernetes acceptance: exec probes, auth, socket, Secret, CNI denial, isolation, pinned images; no listener, no downloads | K164; #161 Kubernetes section; Q159; R161 F7 | K164 installed checklist, each row with a receipt | B10 |
| M6.6 | Install, upgrade and rollback on the exact matrix; Linux and macOS containment as claimed | R161 F7; [SECURITY.md](../../SECURITY.md) | Install, upgrade and rollback logs per platform | B10 |

Stop: any claimed cell without a receipt; a containment claim beyond SECURITY.md; a network listener. Missing evidence does not authorize exclusion (D7): an unrun cell is NOT RUN and the milestone does not pass. Rollback: M5 SHA. Decides: owner.

## M7 · Integrated v1.0.0 candidate and independent acceptance

Entry: M1–M6 GO. One complete source and artifact set frozen (R161 F8).

| Gate | Requirement | Source | Evidence artifact | Blocker |
| --- | --- | --- | --- | --- |
| M7.1 | Every M1–M6 gate re-established on the exact final source and signed artifacts | R161 F8; rule 2 | Proof tuple per #161: SHA, binaries, package hashes, signatures, matrix, failure log | B15 |
| M7.2 | Independent security review and independent consumer review | R161 F8, B14; Q152 Q4 | Reviewer verdicts | B14 |
| M7.3 | Integrated long-run stability, rollback and clean-Windows recheck | R161 F8, B15 | Long-run receipt; rollback log; M1.2 and M1.3 rerun | B15 |
| M7.4 | Explicit owner GO for an integrated RC, then a separate GO for stable | #157 directive; #130; R161 F8 | Owner decision record on #161 | B15 |

Stop: any gate not PASS; any reviewer NO-GO. No partial release. Rollback: source to the M6 SHA; published state stays `v0.10.0-rc.1`; a published candidate with a defect is superseded by a new version, never replaced. Decides: owner only.

## Blocker map

| # | Blocker (R161) | Milestone · gate |
| --- | --- | --- |
| B1 | Merge main, wave 1 and fuzz lock; locked build check | M0.2 |
| B2 | Version bump to the 1.0.0 line | M0.3 |
| B3 | D4 review and cargo-deny green | M0.4 |
| B4 | Signed converged CPU and CUDA builds | M1.1 |
| B5 | Installed structured and typed acceptance | M4.1, M4.2 |
| B6 | #112 platform matrix, 31 cases | M5.1–M5.3 |
| B7 | D2 prerequisites, then ≥30 observations per cell | M2.1–M2.5 |
| B8 | CPU baseline, model fit, matched CUDA, parity tolerance | M3.4, M3.5 |
| B9 | GPU D6 with per-process VRAM | M3.1–M3.3 |
| B10 | SIGTERM drain, seccomp, installed Kubernetes | M6.4–M6.6 |
| B11 | Linux CUDA and macOS Metal cells | M6.1–M6.3 |
| B12 | Per-milestone stop/go and rollback spec | M0.1 |
| B13 | Dispositions for advanced optimizations (open) and #48/#51/#196 (made 2026-12-22) | M4.3, M4.4 |
| B14 | Independent security and consumer review | M7.2 |
| B15 | Integrated long-run, rollback, clean-Windows recheck, owner GO | M1.2, M1.3, M7.1, M7.3, M7.4 |

Gates M1.4–M1.7 and M2.6 have no numbered blocker. They come from finish list items F3 and F4 and from D1, and are marked so in their tables.

## Owner decisions

All rows decided. Recorded on the #161 convergence record (2026-12-22 and 2026-12-23). A decision passes no gate.

| ID | Decision |
| --- | --- |
| OD-1 | This page approved as the #155 milestone specification; the R161 finish list is the GO/NO-GO contract |
| OD-2 | CPU/GPU parity tolerance is set after the matched runs, from their measured variance, for owner approval; M3.5 is REVIEW until then |
| OD-3 | Functional support only; measurements are observations, not budgets |
| OD-4 | ADR-008 accepted (#48 decided, #51 not planned); #196 rejected. Multi-GPU, flash attention, SIMD tokenizer, paged KV and prompt reuse, speculative decoding, encrypted loading, experimental scheduling, A/B and canary rollout ship experimental and unqualified, outside the v1 support promise |
| OD-5 | Reviews by separate agent sessions, never described as an independent organization; the owner gives final acceptance per gate; no independent-assurance claim |
| OD-6 | Version `1.0.0-rc.1`, bumped before further evidence; later candidates `rc.N` as needed |
| OD-7 | M1 to M6 evidence may be taken on development builds, labelled development-qualified; M7 re-establishes everything on release-signed artifacts |
| OD-8 | Long-run: 250 requests per generation fixture; 10 switch cycles per transition pair |
| OD-9 | CLI, IPC, Rust, C and Python supported for existing functionality (structured generation: IPC and CLI only); the four #112 fix plans proceed, each audited |
| OD-10 | Windows Job Object containment accepted as a documented limitation |
| OD-11 | GPU detection is fixed before M3 entry. GPU D6 under the CPU-keyed controller counts for reclamation only, and context is not handed off across a switch; both are v1 limitations |
| OD-12 | Superseded later on 2026-12-23: Linux and Kubernetes qualification move to post-v1 (see below). Earlier: Kubernetes gated v1.0.0 on a single-node cluster in the offline Linux VM |
| OD-13 | The #156 baseline uses the #160 matrix fixtures only |
| OD-14 | One pre-declared warm-up cancel per invocation is discarded. A cell is valid only on an idle host: no build, download, VM or game, and other-process CPU under 10% on average. Invalid cells are kept and marked |
| OD-15 | Zephyr chat template added to the CLI |
| OD-16 | #315 closed on Windows evidence; Ubuntu structured run carried under M6.1 |
| OD-17 | The qualified v1 launch configuration sets `OMP_WAIT_POLICY=PASSIVE` in the environment that spawns the daemon (the daemon reports the inherited policy and never sets it). M2 is measured on that configuration; the default policy is not qualified for the decode and stream stop limits with more than one thread |
| OD-18 | Memory-aware adaptive switching is in v1 scope (owner decision 2026-12-23, an authorised scope addition): a step up only when the host has room in RAM and VRAM now, a step down on sustained host memory shortage, both explained in adaptive status. GG-CORE takes no action on other processes. Plan: [V1_MEMORY_AWARE_SWITCHING_PLAN.md](../integration/V1_MEMORY_AWARE_SWITCHING_PLAN.md); implementation waits for its audit. The NVIDIA CUDA runtime DLLs ship inside CUDA packages unsigned and SHA-256-pinned, never signed with the MythologIQ certificate (same date). |
| OD-19 | MoE experts on the GPU are in v1 scope (owner decision 2026-12-23, an authorised scope addition): `GG_CORE_MOE_EXPERTS=gpu` and `cpu:N` for `qwen4exp` on one CUDA device, admitted only when the projection fits. Plan: [V1_MOE_GPU_EXPERTS_PLAN.md](../integration/V1_MOE_GPU_EXPERTS_PLAN.md). Not natively qualified. |

### macOS (owner decision, 2026-12-23)

macOS is not supported in v1.0.0: no macOS qualification hardware is available. M6.2 is withdrawn, and the macOS cells of M5.1 and M6.6 are removed from the v1 gates. Hosted CI continues to build and unit-test macOS. Documentation must say macOS is built but not qualified. Rows above that still name macOS are superseded by this section.

### Linux and Kubernetes (owner decision, 2026-12-23)

The v1.0.0 target is Windows 11 x64, CPU and CUDA. Linux and Kubernetes qualification move to post-v1: M6.1, M6.4 and M6.5 are withdrawn, and the Linux cells of M5.1 and M6.6 are removed from the v1 gates. M6.3 (Windows CUDA) and the Windows rows of M6.6 remain. The Ubuntu structured run carried from #315 (OD-16) moves with M6.1. Hosted CI continues to build and test Linux. Documentation must say Linux and the Kubernetes chart are built but not qualified in v1.0.0; no Linux containment or Kubernetes acceptance claim is made for v1.0.0.

For M5.1's Windows-only v1 gate, run `python -I scripts/qualification/conformance_receipts.py --platform-matrix --v1-windows-scope --source-sha <exact-source-sha> --evidence <assertions.json> --fail-on-incomplete`. The bundled 31-case inventory is preserved: 12 Windows rows are required, 10 Linux and 9 macOS rows are deferred, not passed or erased. Without `--v1-windows-scope`, the original strict three-platform check remains in force. All submitted rows, including deferred evidence, are validated. Exit 0 under the scoped check means required rows contain recorded evidence assertions, **not** verified acceptance; status remains HOLD, release_authorized=false, evidence_attested=false. OS version, x64 architecture, actual CPU/CUDA cells, installed consumers, independent review, signing and owner GO remain separate gates. Run the model-free checker tests with `python -I -m unittest discover -s scripts/qualification -p 'test_conformance*.py'`.
