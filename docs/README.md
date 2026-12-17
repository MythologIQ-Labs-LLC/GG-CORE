# Documentation

Start with the [root README](../README.md) and the [architecture index](../ARCHITECTURE_INDEX.md). Source and tests in `core-runtime/` outrank any document here. When a document disagrees with the code, the document is wrong.

The [repository hygiene audit](REPO_HYGIENE_AUDIT.md) classifies every area of the repository as current, historical or awaiting an owner decision.

## Current

| Document | Purpose |
| --- | --- |
| [SECURITY.md](../SECURITY.md) | Security posture, per-platform containment, configuration and known gaps |
| [RELEASE_SUPPORT_AND_MAINTENANCE.md](RELEASE_SUPPORT_AND_MAINTENANCE.md) | Release-candidate scope, smoke test, troubleshooting and rollback |
| [USAGE_GUIDE.md](USAGE_GUIDE.md) | Daemon, CLI, Rust, C FFI, Python and raw IPC usage |
| [IPC_PROTOCOL_SCHEMA.md](IPC_PROTOCOL_SCHEMA.md) | Framing and message examples (the wire types in source win on drift) |
| [FEATURE_INDEX.md](FEATURE_INDEX.md) | Feature to source to test evidence map |
| [architecture/CORE_RUNTIME_ARCHITECTURE.md](architecture/CORE_RUNTIME_ARCHITECTURE.md) | Code-grounded runtime architecture |
| [security/THREAT_MODEL.md](security/THREAT_MODEL.md) | Threat model (last reconciled 2026-07-08) |
| [BENCHMARKS.md](BENCHMARKS.md) | Benchmark methodology and recorded baselines, with their limits |
| [integration/](integration/) | v1 plans, audits and evidence records for specific issues |
| [performance/](performance/) | Packaged latency tooling and backend evidence matrix |
| [operations/QUICKSTART.md](operations/QUICKSTART.md), [operations/K8S_MONITORING_RBAC.md](operations/K8S_MONITORING_RBAC.md) | Kubernetes preflight and its qualification boundary |

## Governance records

`CONCEPT.md`, `ARCHITECTURE_PLAN.md`, `META_LEDGER.md`, `SHADOW_GENOME.md`, `SYSTEM_STATE.md`, `BACKLOG.md` and `GOVERNANCE_INDEX.md` are the project's governance artifacts. The `plan-*.md` and `research-brief-*.md` files in this folder are dated process records from specific work cycles. They describe the code at the time they were written. See the hygiene audit for the state of the governance framework.

## Historical

Documents that carry a "Historical document" banner describe an earlier codebase, including its older product names. They are kept for traceability, not as a description of current behavior. This includes `testing/`, `build/`, `analysis/`, `compliance/`, most of `security/` other than the threat model, `prompts/`, and the older operations runbooks.
