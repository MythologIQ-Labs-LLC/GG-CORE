# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Identity

**GG-CORE** (Greatest Good - Contained Offline Restricted Execution) is a **local inference runtime**, not an optional plugin, a UI or an external-provider router. It performs inference computation only and has no *intended* business, tool or data authority. The daemon's OS confinement varies by platform; do not claim universal isolation. See `SECURITY.md`.

GG-CORE is a standalone upstream component. Applications consume it through its IPC, Rust, C FFI and Python surfaces; the consuming application owns UI, policy, provider routing and process supervision. Do not name or depend on any particular consumer in this repository.

**Philosophy**: Built on triage principles ("Greatest Good for the Greatest Number"). Resource-aware runtime that prioritizes system stability over individual request ego.

## Governance: Qortara Logic

This repository is governed by **Qortara Logic**. Read `AGENTS.md` (Qortara governed-work routing), `GOVERNANCE.md`, `SECURITY.md` and `ARCHITECTURE_INDEX.md`, whose canonical architecture owner register is `docs/README.md`.

- Governance evidence lives in `.qortara/` (`ledger.jsonl`, `shadow.jsonl`). The ledger started a new genesis on 2026-12-17. Record entries only through Qortara's own recording path; never hand-edit `.qortara/` history or fabricate passing results.
- The earlier QoreLogic A.E.G.I.S. / Qor-logic record (`META_LEDGER.md` and related files) is preserved, unmodified and not continued, in `docs/archive/governance-legacy/`. Do not append to it.
- The `/ql-*` and `/qor-*` commands are retired for this repository.
- Risk grades still apply: L1 (docs/UI only) → L2 (logic changes) → L3 (security/auth). L2/L3 work needs an audited plan before implementation.

## Architecture Constraints

### Design Principles (C.O.R.E.)
- **Contained**: Qualified Linux seccomp daemon, Windows Job Object memory/process containment **without** network/filesystem/principal isolation, and **no macOS daemon sandbox**. In-process embedding inherits the host's privileges.
- **Offline**: No HTTP, REST, WebSocket, cloud-provider or download inference path in GG-CORE. The complete no-network rule requires host OS enforcement on Windows/macOS.
- **Restricted**: IPC-only communication with authenticated callers
- **Execution**: Pure compute, no business logic or decision authority

### Security Boundaries
| Boundary | Rule |
|----------|------|
| Process | Managed daemon separated from host; Linux seccomp, Windows Job Object resource/process limits (not AppContainer), macOS no sandbox. In-process Rust/FFI has no separate process boundary. |
| Filesystem | Model loader enforces physical `models/`/`tokenizers/` path confinement, no-follow opens and manifest integrity when present. This is **not** an OS-wide deny-all filesystem sandbox. |
| Network | GG-CORE exposes only local IPC; a platform-wide network deny is **not** enforced by Windows Job Objects or default macOS deployment. |
| IPC | Named pipes/Unix sockets only. No HTTP/REST/WebSocket/localhost ports. |

### Forbidden Modules
If these exist, scope creep has occurred—ABORT:
- `auth/`, `vault/`, `synapse/`, `plugins/`, `network/`

### Forbidden Dependencies
- `reqwest`, `hyper`, any WebSocket library, filesystem traversal libraries

**Release authority:** Do not modify, tag or publish the qualified functional/security RC without the owner gate in [#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130). Source/head SHA and actual packaged tests outrank old architecture/roadmap prose. The RC scope is CPU GGUF and one resident model; performance superiority, model hot-swapping and GPU are not qualified. See `docs/RELEASE_SUPPORT_AND_MAINTENANCE.md`.

## Code Quality Rules (Section 4 Razor)

All code must satisfy:
- Functions ≤ 40 lines
- Files ≤ 250 lines
- Nesting ≤ 3 levels

Violations block implementation.

## Current Structure (Rust)

```
core-runtime/
├── src/
│   ├── main.rs, cli_parser.rs, cli_help.rs   # gg-core-cli entry point and help
│   ├── lib.rs              # Public API (Runtime façade)
│   ├── cli/                # CLI commands: probes, status, infer, models, config, verify
│   ├── ipc/                # IPC server, auth, framing, protocol types
│   ├── scheduler/          # Queue, priority, batching, workers, cancellation
│   ├── engine/             # Inference, GGUF/ONNX backends, streaming, tokenizer
│   │   └── moe/            # Mixture of Experts (experimental)
│   ├── models/             # Loader, containment, integrity, registry, lifecycle, selection
│   ├── memory/             # Pools, limits, KV and prompt cache
│   ├── security/           # Prompt-injection scan, PII sanitization, encryption library
│   ├── sandbox/            # Platform containment (seccomp, Job Object)
│   ├── telemetry/          # Metrics, spans, security event log
│   ├── k8s/, deployment/   # Kubernetes types and canary/blue-green helpers (scope under review)
│   ├── ab_testing/, shim/  # Variant traffic and rate-limit shim
│   ├── ffi/                # C FFI bindings
│   └── python/             # PyO3 Python bindings
├── include/gg_core.h       # Generated C header (cbindgen)
├── tests/, benches/, fuzz/
└── Cargo.toml
```

GPU (CUDA, Metal, multi-GPU), model hot-swap and adaptive speculative decoding exist as feature-gated or experimental code; none is qualified.

## Key Documents

- `README.md` - What GG-CORE does today, checked against source
- `ARCHITECTURE_INDEX.md` → `docs/README.md` - Architecture owner register
- `docs/architecture/CORE_RUNTIME_ARCHITECTURE.md` - Full technical specification
- `docs/CONCEPT.md` - The "Why" and design philosophy (design vision, not a release spec)
- `docs/ARCHITECTURE_PLAN.md` - Workspace interface contract
- `docs/REPO_HYGIENE_AUDIT.md` - What was archived or removed, and why

## Temporary v1 accelerated delivery profile (branch-scoped)

Only on `develop/v1.0.0` and its explicitly reserved work branches: read `docs/integration/V1_ACCELERATED_DELIVERY.md` and `docs/integration/V1_ACCELERATED_ASSURANCE.md` before implementation. The profile changes verification placement, not release acceptance or authority. Protected main and all other initiatives retain standard CI-guarded operation. Remove/deactivate this active pointer at profile exit before protected integration.

## Windows code signing

GG-CORE is in the MythologIQ Labs Windows code-signing scope. Follow the canonical standard, `MythologIQ-Labs-LLC/Myth-Tech-Forge` at `docs/WINDOWS_CODE_SIGNING_STANDARD.md`; don't improvise a different signing path.

- Sign **release builds** (a release tag or a manual release): `gg-core-cli.exe`, `gg_core.dll` and any GG-CORE installer (inner binaries first, then the installer). Leave bundled third-party DLLs, such as the MSVC runtime and NVIDIA CUDA runtime, with their vendor signatures. PR and CI builds are never signed.
- Service: Azure Artifact Signing, endpoint `https://eus.codesigning.azure.net/`, account `MythologIQ-Labs-Signing`, certificate profile `mythologiq-labs-public-release`. Publisher: `MythologIQ Labs, LLC`. Always timestamp.
- Never call a binary or release signed until `signtool verify /pa` passes and the signer is `MythologIQ Labs, LLC`. Record that output, with pre- and post-signing hashes, in the evidence.
- Only the owner account can sign, locally. Do not add CI signing or touch `.github/workflows` for it. Do not create service principals, secrets, role assignments or federated credentials for signing without owner approval, and never commit credentials.
- Owner-approved development exception (2026-12-17, [#289](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/289)): VM-built GPU qualification test executables, the standalone llama.cpp reference binaries and the candidate `gg-core-cli.exe` for local #289 development packages may be signed locally by the owner so Smart App Control runs them. They are never published. A development signature is not a release and not official qualification evidence; see [Myth-Tech-Forge#511](https://github.com/MythologIQ-Labs-LLC/Myth-Tech-Forge/pull/511).

<!-- BEGIN QORTARA GOVERNANCE: managed by qortara repository init -->
## Qortara governance for Claude

Read AGENTS.md at the repository root first and apply its Qortara governed-work
routing together with existing Claude instructions. Follow the accepted
GOVERNANCE.md, SECURITY.md, architecture entrypoint, and Qortara lifecycle
checks, routed by AGENTS.md's host-capability routing: the native CLI is
optional, partial evidence is never a pass, and a gate with no equivalent path
holds only the operation that depends on it. Do not bypass a failing check,
claim owner approval, or edit .qortara/ history by hand. Stop on conflicting
instructions or unverified authority; request the authorized owner's
resolution. Record NOT_ESTABLISHED owner policy as an open owner action and
continue only work that does not depend on it.
For principal-dependent work, follow AGENTS.md's canonical owner-register
identity mapping before claiming an enrolled agent or independent reviewer.
Claude's model, account, session and role labels are not a protected host
binding. Report AGENT_PRINCIPAL_NOT_ESTABLISHED if independently verified
principal evidence is absent; do not silently replace the repository owner's
identity contract. Existing host-authorized ordinary work retains its own
separate governance and admission checks.
Claude instructions are guidance, not a substitute for runtime enforcement.
<!-- END QORTARA GOVERNANCE -->
