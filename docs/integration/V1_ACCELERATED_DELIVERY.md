# GG-CORE v1.0.0 — temporary accelerated delivery charter

**Status:** ACTIVE for the isolated v1 initiative only, owner-authorized 2026-12-02.  
**Development target:** `develop/v1.0.0` (not release-qualified).  
**Protected baseline:** `main@3f2308f41a440793e4cba1eb450e7849994813f0` at activation.  
**Initial imported candidate:** `4089f2e8683616bb23bffe36c4d4230eebd6d549` (#314 staged correction, 15 commits ahead of main, zero behind).  
**Default for all other work and after exit:** existing CI-guarded development and protected integration.  
**Purpose:** reach feature-complete, coherent, fully qualified standalone v1.0.0 with fewer repeated release-grade runs on transient trees.

## Authority and hard boundaries

The owner authorized temporary accelerated v1 development and its setup. This does not authorize production integration, tags/releases, publishing, consumer repins, weakening acceptance criteria, changes to protected main, global workflow disable, security-policy exceptions, or bypass of platform/organizational rules. Existing release authority (#130/#161 and applicable support matrix) remains controlling. Existing frozen RC remains untouched. No tag creation, manual release dispatch, merge to main, or downstream deployment from this branch. Branch isolation is not a technical prohibition on a privileged actor creating a release tag; verify applicable enforcement and do not claim enforcement not established. Escalate any discovered automatic promotion path before continuing.

## Operating model

- Direct, atomic commits to the isolated development target are permitted only after scoped plan, applicable audit, targeted verification and exact-head integration reconciliation. Prefer independent short-lived work branches where simultaneous edits conflict; no blind force-push, no overwriting other lanes. Reserve files/components, record base/head, handoff and review evidence; serialize shared lockfile, ledger, dependency and integration writes through one integrator at a time.
- No routine hosted CI per development increment. Existing Rust/CodeQL workflows target main, but several path-filtered PR workflows can run against any base. Prefer direct leased fast-forward integration or history-preserving merge commits on this isolated branch, not PR creation/retargeting by default. Check actual triggers before every remote operation. Do not disable workflows or cancel unrelated/authorized runs. New hosted allocation requires explicit owner authorization or a later documented approved budget.
- Retain targeted compilation, fmt/lint, behavioral regressions, negative controls, independent/adversarial review and mandatory L2/L3 governance appropriate to the change. Native memory ownership, auth, model custody, GPU allocation and unsafe/FFI changes require early risk-specific checks; no dependent implementation relying on an unverified critical invariant. No blanket no-test approach. If the execution host lacks Cargo/hardware, stage bounded work, label NOT RUN and assign to the capable lane before dependent adoption.
- Keep exact commits, test commands/results, failed attempts, source and binary identities, environments, and applicable ledger lineage. Do not fabricate or promote predecessor evidence. Every deferred obligation has risk, owner, due checkpoint, explicit rationale and required acceptance. Unknown, stale, skipped, canceled and unrun are not PASS. Maintain `V1_ACCELERATED_ASSURANCE.md` as a concise cross-reference, not a replacement for canonical ledger or issue evidence.
- Preserve active Claude lanes and current branches/PRs. Reconcile source and audit history before integration; do not retarget/close existing PRs or discard work without proof and coordination. Development-integrated is not main-merged or released. Do not close issues whose actual acceptance is not met.
- Keep architecture and v1 scope anchored to #160/#161 and applicable milestones; no unrelated features or upstream product implementation. Existing Section 4 Razor, security boundaries, licensing, and protected integration rules remain. Owner decisions (including #112 nullable compatibility and #137 switch policy if unresolved) remain explicit.

## Development and qualification milestones

| Checkpoint | Objective | Minimum evidence before dependent progression |
| --- | --- | --- |
| C0 | Baseline and coordination | Exact heads, ancestry, workflow triggers, active owners, assurance register, safe isolated target |
| C1 | Runtime custody and ownership | Corrected dependency graph/resolver; focused ownership, cancel, drain, budget reclamation, mapped loader mutation tests; independent risk review |
| C2 | Switching and backend selection | C1 invariants, integrated model handle/ID, admission, switch rollback/recovery, truthful support state, native targeted probes |
| C3 | GPU and interfaces | Justified pre-weight/context memory admission, platform/device controls, CPU/GPU parity as applicable, typed IPC and public contract decisions; targeted negative controls |
| C4 | Feature-complete integration and performance | All scoped features implemented; integrated functional/regression tests, representative benchmarks, full outstanding debt inventory and final qualification plan |
| C5 | Frozen v1 qualification | Complete existing supported-platform/feature/security/native/packaged/consumer/benchmark and release obligations on exact final integrated candidate; required owner authorization |

Sequence is a coordination proposal, not a replacement for #160/#161; independent work can proceed in parallel. Checkpoints may be subdivided when risk requires. Stop dependent work on failed safety invariants, broken builds on shared integration, unauthorized scope, lost evidence, unexpected release trigger, or unresolved ownership conflict. Recover using known commits; preserve failures. At each checkpoint and at least every active development day review debt, progress, remaining scope and cost. If debt grows without credible resolution, verification becomes unavailable, or integration failures compound, stop acceleration for affected scope and restore standard/stronger checks. Owner can revoke at any time.

## Exit and measurement

This profile expires on v1 qualification/release disposition, owner revocation, or inability to preserve the above boundaries. Freeze a candidate, clear applicable deferred obligations using existing acceptance standards, run authorized full qualification, and verify the actual integrated main tree and release artifact before owner release decision. Remove/deactivate branch-only active instructions before protected integration; retain charter and historical evidence as archival records. Standard CI-guarded development resumes automatically as the default; no permanent policy change.

Track elapsed time to feature-complete and qualified delivery, hosted runs/minutes and superseded runs, rework, defects found by stage, and remaining obligations. Compare comparable prior qualification work; no invented savings or quality equivalence. This is a bounded experiment in verification placement, not permission to change release quality.
