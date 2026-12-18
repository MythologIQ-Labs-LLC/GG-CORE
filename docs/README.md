# Documentation

Start with the [root README](../README.md) and the [architecture index](../ARCHITECTURE_INDEX.md). Source and tests in `core-runtime/` outrank any document here. When a document disagrees with the code, the document is wrong.

The [repository hygiene audit](REPO_HYGIENE_AUDIT.md) records what was archived, removed or renamed on 2026-12-17, and why.

## Architecture owner register

This is the canonical architecture owner register that [ARCHITECTURE_INDEX.md](../ARCHITECTURE_INDEX.md) routes to under Qortara Logic. Each architecture page below has one entry here. Listing a page records where design authority lives; it does not grant approval. Owner acceptance of these pages under Qortara Logic is **NOT_ESTABLISHED**: they were written under the earlier governance process and have not yet been re-accepted.

| Owner page | Scope | Status |
| --- | --- | --- |
| [architecture/CORE_RUNTIME_ARCHITECTURE.md](architecture/CORE_RUNTIME_ARCHITECTURE.md) | Runtime design, module ownership, security pipeline, IPC and embedding surfaces | Current; code-grounded background |
| [architecture/ADR-006-DEPLOYMENT-STRATEGIES.md](architecture/ADR-006-DEPLOYMENT-STRATEGIES.md) | Canary and blue-green Kubernetes deployment resources | Decision record; not qualified ([#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164)) |
| [architecture/ADR-007-TIERSYNERGY-ADAPTIVE-SPECULATIVE-DECODING.md](architecture/ADR-007-TIERSYNERGY-ADAPTIVE-SPECULATIVE-DECODING.md) | Adaptive speculative decoding | Decision record; experimental, not qualified |
| [architecture/ADR-007-CONSOLIDATION-AUDIT.md](architecture/ADR-007-CONSOLIDATION-AUDIT.md) | Audit of the ADR-007 implementation | Supporting record for ADR-007 |
| [architecture/V1_1_ADAPTIVE_HETEROGENEOUS_INFERENCE.md](architecture/V1_1_ADAPTIVE_HETEROGENEOUS_INFERENCE.md) | Proposed v1.1 CPU/GPU plan selection | Proposal; design only |

Versioned contracts these pages rely on: [ARCHITECTURE_PLAN.md](ARCHITECTURE_PLAN.md) (workspace interfaces), [IPC_PROTOCOL_SCHEMA.md](IPC_PROTOCOL_SCHEMA.md), [integration/V1_BACKEND_CAPABILITY_CONTRACT.md](integration/V1_BACKEND_CAPABILITY_CONTRACT.md), [integration/V1_EMBEDDED_CONTRACT_BASELINE.md](integration/V1_EMBEDDED_CONTRACT_BASELINE.md) and the [producer contract](integration/COREFORGE_PRODUCER_CONTRACT.md).

## Current

| Document | Purpose |
| --- | --- |
| [SECURITY.md](../SECURITY.md) | Security posture, per-platform containment, configuration and known gaps |
| [GOVERNANCE.md](../GOVERNANCE.md), [AGENTS.md](../AGENTS.md) | Qortara Logic governance and agent routing |
| [RELEASE_SUPPORT_AND_MAINTENANCE.md](RELEASE_SUPPORT_AND_MAINTENANCE.md) | Release-candidate scope, smoke test, troubleshooting and rollback |
| [USAGE_GUIDE.md](USAGE_GUIDE.md) | Daemon, CLI, Rust, C FFI, Python and raw IPC usage |
| [FEATURE_INDEX.md](FEATURE_INDEX.md) | Feature to source to test evidence map |
| [CONCEPT.md](CONCEPT.md) | Design philosophy (vision, not a release specification) |
| [security/THREAT_MODEL.md](security/THREAT_MODEL.md) | Threat model (last reconciled 2026-07-08) |
| [security/UNSAFE_AUDIT.md](security/UNSAFE_AUDIT.md) | `unsafe` inventory, with its superseded conclusion marked |
| [BENCHMARKS.md](BENCHMARKS.md) | Benchmark methodology and recorded baselines, with their limits |
| [integration/](integration/) | v1 plans, audits and evidence records for specific issues |
| [performance/](performance/) | Packaged latency tooling and backend evidence matrix |
| [model-support/](model-support/) | Model-agnostic v1 requirements |
| [operations/QUICKSTART.md](operations/QUICKSTART.md), [operations/K8S_MONITORING_RBAC.md](operations/K8S_MONITORING_RBAC.md), [operations/RCA_TEMPLATE.md](operations/RCA_TEMPLATE.md) | Kubernetes preflight, its qualification boundary, and the incident review template |
| [research/](research/) | Current research briefs |
| [release/](release/), [qualification/](qualification/), [review/](review/) | Release, qualification and review evidence (owner-gated by [#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130)) |

## Archive

Material that is not part of current work, including the earlier QoreLogic / Qor-logic governance record and its Merkle ledger, v0.5–v0.8 era documents, old plans and the retired test harness, is in [archive/](archive/README.md). It is kept unmodified for traceability.
