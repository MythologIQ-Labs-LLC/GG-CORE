# Repository Hygiene Audit

**Date:** 2026-12-17 · **Base:** `main@096a44a` · **Scope:** every top-level path, `docs/`, `plans/`, `models/`, `.claude/`, `.agent/`, `.qor/`

This audit lists content that is stale, misleading or misplaced, checks what each item claims against the current source, and recommends **keep**, **update**, **archive** (move under `docs/archive/` with a note) or **delete**. Dates are the last commit to the path (`git log -1 --format=%cs -- <path>`).

Sections 1–9 are the findings as first recorded, with the recommendation made at the time; paths are the original ones. The owner's decisions and what was then done are in §10–§12. Release, RC and acceptance evidence documents and `.github/workflows/**` were not changed.

## Summary

| Area | Finding | Action taken in this change |
| --- | --- | --- |
| Legacy branding | Hearthlink, Veritas SPARK and "COREFORGE CORE Runtime" names remain in a logo, the LICENSE, Kubernetes CRDs, Helm labels and older docs | Older docs marked historical; deletions and renames listed for approval |
| Root clutter | Vendored `protoc`/`ninja` binaries, a protobuf zip, 8 `.bat` scripts hardcoded to `G:\MythologIQ\CORE`, a stale status file | Listed for approval |
| `plans/` | Feb–Mar 2026 plans and security reports for v0.5/v0.6, 110+ links that did not resolve | Marked historical; links repaired; archive proposed |
| `models/` | One Git LFS GGUF test fixture that tests and the release job use | Keep |
| `.claude/` | The older QoreLogic A.E.G.I.S. `ql-*` bundle, unchanged since 2026-02-03, plus a committed personal `settings.local.json` | Listed for owner decision |
| Governance | Artifacts of two frameworks are mixed; the Merkle ledger fails the current verifier | Gap and owner decisions below |
| Docs | About 45 Feb–Mar 2026 docs presented stale status as current; 251 broken relative links | 45 docs marked historical; links repaired; `docs/README.md` rewritten |
| README | Mostly accurate, but several claims had drifted from source | Rewritten and checked against source |

## 1. Root of the repository

| Path | Last commit | What it claims or is | Supported by current source? | Recommendation |
| --- | --- | --- | --- | --- |
| `HEARTHLINK-CORE.png` | 2026-02-14 | Old "Hearthlink Core" logo (the owner's "hearthlink core.png") | No. Referenced only by an August review that already flagged it. The current logo is `docs/assets/gg-core-logo.png`; the files differ. | **Delete** |
| `protoc.zip` | 2026-02-15 | Protobuf compiler archive, force-added past the `*.zip` ignore rule | No code uses it. CI installs `protoc` for `onnx`. | **Delete** |
| `bin/protoc.exe`, `bin/ninja.exe` | 2026-02-15 | Vendored third-party Windows binaries (11 MB, 0.5 MB) | Only the root `.bat` scripts and old docs refer to `G:\MythologIQ\CORE\bin`. Unsigned third-party executables in a source repo are a supply-chain liability. | **Delete** |
| `readme.txt` | 2026-02-15 | Google's protoc distribution readme | Belongs to `protoc.zip` | **Delete** |
| `include/google/protobuf/*.proto` | 2026-02-15 | Protobuf well-known types from the protoc zip | No build uses them. CLAUDE.md's `include/` means `core-runtime/include/gg_core.h`. | **Delete** |
| `benchmark_status.txt` | 2026-02-15 | `"Benchmarks running..."` | No | **Delete** |
| `bench_full.bat`, `bench_ipc.bat`, `bench_memory.bat`, `build_full.bat`, `build_gguf.bat`, `check_build.bat`, `test_gguf.bat`, `test_optimizations.bat` | 2026-02-15/16 | One developer's build shortcuts | No. Hardcoded `G:\MythologIQ\CORE` paths and "Visual Studio 18". `cargo` commands in the README replace them. | **Delete** |
| `ARCHITECTURE_INDEX.md` | 2026-11-27 | Canonical architecture map | Yes, mostly. Names CoreForge as a downstream consumer and links `COREFORGE_PRODUCER_CONTRACT.md`. | **Keep**; owner decides on the CoreForge wording (decision D6) |
| `CHANGELOG.md` | 2026-11-13 | Release chronology | Release history; not reviewed line by line | **Keep** (release document; not edited) |
| `CLA.md`, `LICENSE` | 2026-02-19 | Legal | `LICENSE` line 189 reads "Copyright 2024-2026 Veritas SPARK Contributors", a legacy product name | **Update** `LICENSE` copyright line (owner/legal decision D7) |
| `CLAUDE.md` | 2026-12-03 | Agent instructions, A.E.G.I.S. lifecycle | Partly. See §7 and §5. | **Update** after the governance decision |
| `README.md` | this change | Product description | Rewritten and checked against source (§8) | **Keep** |
| `ROADMAP.md` | 2026-11-05 | Roadmap rebuilt from code at the 2026-11-05 checkpoint | Dated statements are labeled. Cites [#136](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/136) as open; it closed 2026-11-19. | **Update** at the next roadmap pass |
| `SECURITY.md` | 2026-11-12 | Security posture | Yes, with one internal contradiction (§9) | **Update** one row (owner, since it is a security claim) |
| `.gitattributes` | 2026-03-23 | Only the LFS rule for `*.gguf` | Lacks the LF pin the current governance tooling seeds (§5) | **Update** with the governance scaffold |
| `.gitignore` | 2026-11-04 | Ignores `*.zip`, `PRIVATE/`, two proprietary files | `protoc.zip` is tracked despite the rule | **Keep** |
| `.github/` (non-workflow) | 2026-08-11 | `dependabot.yml`, CodeQL config | Yes | **Keep**. Workflows not reviewed for change (protected). |
| `.agent/`, `.qor/` | 2026-11-28, 2026-08-01 | Governance staging and gate artifacts | See §4 and §5 | See §4 |
| `core-runtime/` | 2026-12-04 | The crate | Source of truth | **Keep**; see §6 for its stale scripts |
| `fixtures/prompts/` | 2026-02-16 | Prompt fixtures | Not referenced by CI | **Keep** pending a usage check |
| `k8s/` | 2026-11-25 (helm), 2026-02-19 (crds, examples) | Helm chart, CRDs, examples | Partly. See §3. | **Update** |
| `models/` | 2026-03-23 | Qwen2.5-0.5B Q4_K_M GGUF via Git LFS (469 MB) | Yes. Real-model tests and the release workflow use this exact file and SHA-256. | **Keep** |
| `plans/` | 2026-02-19 to 2026-03-23 | v0.6.0 and scalability plans, March security reviews | No longer current. See §2. | **Archive** |
| `scripts/` | 2026-11-29 | Qualification, packaging, benchmark tooling | Current, except the download scripts (§6) | **Keep** |
| `testing/` | 2026-11-14 (docs), Feb 2026 (configs, scripts) | Tier 1–3 harness | `testing/docs/README.md` is already marked historical; scripts are wired to no workflow | **Archive** |
| `tools/eval_gates.ps1` | 2026-02-22 | Evaluates `plans/scalability-benchmark-gates.yaml` | Nothing calls it | **Archive** with `plans/` |

## 2. `plans/`

All files are from the v0.5–v0.6 era (2026-02-19 to 2026-03-23). The newest change is the March security-review batch.

| Path | Last commit | Claims | Current? | Recommendation |
| --- | --- | --- | --- | --- |
| `plans/v0.6.0-execution-plan.md` | 2026-02-19 | v0.6.0 plan, "Planning" | No; the crate is at 0.10.0-rc.1 | **Archive** (marked historical) |
| `plans/scalability-phase-sprint-plan.md`, `scalability-benchmark-gates.yaml`, `scalability-gate-*.json` | 2026-02-22 | Scalability gates, "planned" | No; only `tools/eval_gates.ps1` reads them | **Archive** |
| `plans/SECURITY_PERFORMANCE_REVIEW.md`, `SECURITY_REVIEW_REPORT.md`, `adversarial-security-audit.md`, `e2e-security-review.md` | 2026-03-23 | Security findings against "MythologIQ CORE" source lines | No; line numbers and files have moved, and SECURITY.md supersedes them | **Archive** (marked historical; links repaired) |
| `plans/checkpoints/` | 2026-03-23 | Checkpoint records | Historical | **Archive** |

Current plans live in `docs/plan-*.md`, `docs/integration/*_PLAN.md` and issues.

## 3. Legacy branding and old product names

| Where | What | Recommendation |
| --- | --- | --- |
| `HEARTHLINK-CORE.png` | Old logo | **Delete** (§1) |
| `LICENSE` line 189 | "Veritas SPARK Contributors" | **Update** (D7) |
| `k8s/crds/canary.yaml`, `k8s/crds/environment.yaml`, `k8s/examples/*.yaml` | CRD group `veritas.hearthlink.ai`, kinds `VeritasCanary`/`VeritasEnvironment` | **Update or archive** (D8). They contradict the Rust CRD types in `core-runtime/src/k8s/types.rs`, which use `gg-core.io/v1` and `GgCoreRuntime`/`GgCoreModel`. |
| `k8s/helm/gg-core/templates/{bluegreen-service,canary-cr,canary-deployment,environment-cr,rbac}.yaml` | Labels `gg-core.hearthlink.ai/*` | **Update** (D8). Renaming labels changes deployed selectors, so it is a behavior change, not a cleanup. |
| `k8s/helm/gg-core/values.yaml`, `Chart.yaml` | Image tag `0.5.0`, `appVersion` `0.8.1` | **Update** when the chart is qualified ([#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164)) |
| `docs/security/CRYPTOGRAPHIC_DESIGN.md`, `FIPS_SECURITY_POLICY_DRAFT.md`, `INTERNAL_AUDIT_REPORT.md` | Describe a fixed salt `"hearthlink-core-salt"` | Marked historical. Source uses a per-installation salt file `.gg-core-salt` (`core-runtime/src/security/encryption_key.rs`). |
| `docs/operations/DEPLOYMENT_TROUBLESHOOTING.md` | Security contact `security@hearthlink.ai` | Marked historical. The real channel is GitHub private vulnerability reporting (SECURITY.md). |
| `docs/prompts/GG_CORE.md`, `docs/RECOMMENDED_MODELS.md` | Expand GG-CORE as "Secure Performance-Accelerated Runtime Kernel" (the old SPARK name) | Marked historical |
| `docs/analysis/PROJECT_SUMMARY.md`, `docs/security/THREAT_MODEL.md`, `plans/*` | "COREFORGE CORE Runtime", "MythologIQ CORE" | Historical banners on the first and last; THREAT_MODEL's title needs an **update** (it is still linked as current) |
| `docs/operations/CHAOS_RUNBOOK.md`, `INCIDENT_RESPONSE.md`, `docs/META_LEDGER.md` | "Veritas" names | Runbooks marked historical; ledger is append-only and stays as written |
| `core-runtime/tests/ipc_server_test.rs:138` | Test pipe name `veritas-test-…` | **Update** in a code change (cosmetic) |

## 4. `.claude/`, `.agent/` and `.qor/`

| Path | Last commit | What it is | Current? | Recommendation |
| --- | --- | --- | --- | --- |
| `.claude/commands/ql-*.md`, `.claude/commands/agents/`, `references/`, `scripts/` | 2026-02-03 | QoreLogic A.E.G.I.S. skill bundle (`/ql-audit`, `/ql-plan`, …) copied from a `qorelogic/Claude` source | Superseded by the `qor-*` S.H.I.E.L.D. skills the project actually used from July 2026 (`.qor/gates/`, `docs/plan-*.md`) | **Delete or archive** after D1 |
| `.claude/hooks/*.json` | 2026-02-03 | Hook definitions | Not wired: there is no `.claude/settings.json`, and the format in `.claude/README.md` is not a Claude Code hook schema | **Delete** after D1 |
| `.claude/templates/`, `.claude/docs/`, `.claude/manifest.json`, `.claude/README.md`, `.claude/INSTALL.md` | 2026-02-03 | Bundle templates and install notes | Superseded | **Delete** after D1 |
| `.claude/agents/.gitkeep`, `.claude/improvements/.gitkeep` | 2026-02-03 | Empty placeholders | No | **Delete** |
| `.claude/settings.local.json` | 2026-02-18 | One developer's local permission allowlist (80 lines), including broad `Bash(cmd.exe:*)` and `G:/MythologIQ/CORE` paths | `*.local.json` is meant to be untracked. No secrets found. | **Untrack** (`git rm --cached`) and add to `.gitignore` |
| `.agent/staging/*.archived` (19 files), `plan-*.md`, `BASELINE_METRICS.md`, `PROBLEM_DIAGNOSTICS.md` | Feb–Aug 2026 | Old A.E.G.I.S. audit reports and plans | Historical | **Archive** |
| `.agent/staging/AUDIT_REPORT.md` | 2026-11-28 | Current working audit report slot used by the governance skills | Yes | **Keep** |
| `.qor/gates/` (47 sessions) | 2026-07-08 to 2026-08-01 | Qor-logic gate artifacts | Yes, as records | **Keep** |

## 5. Governance framework: what is installed

There are two generations of governance material in the repository.

| Component | Framework | Present? | Notes |
| --- | --- | --- | --- |
| `/ql-*` commands in `.claude/commands/` | QoreLogic A.E.G.I.S. | Yes | Stale bundle (§4). CLAUDE.md still names this lifecycle. |
| `docs/CONCEPT.md`, `docs/ARCHITECTURE_PLAN.md` | Both | Yes | `qor-logic governance-health`: OK |
| `docs/META_LEDGER.md` (208 entries) | Both | Yes | `governance-health`: **DAMAGED**. See below. |
| `docs/SYSTEM_STATE.md`, `SHADOW_GENOME.md`, `BACKLOG.md`, `FEATURE_INDEX.md`, `GOVERNANCE_INDEX.md` | Qor-logic S.H.I.E.L.D. | Yes | OK. `GOVERNANCE_INDEX.md` is stale (last reviewed 2026-08-01) and seven governance docs are unregistered in it. |
| `.qor/gates/`, `.agent/staging/` | Qor-logic | Yes | Gate artifacts stop at 2026-08-01 |
| `.qor/session/.gitkeep` | Qor-logic seed | **No** | The `.gitignore` seed block for `.qor/session/` is present |
| LF pin in `.gitattributes` for `docs/*.md`, `docs/**/*.md`, `.qor/**` | Qor-logic seed | **No** | Seal digests assume LF bytes |
| `.qorlogic/config.json` (`qor-logic init`) | Qor-logic | **No** | |
| Repo-scoped skill install record | Qor-logic | **No** | `qor-*` skills are installed at user scope on this machine only (qor-logic 0.176.1) |
| `qortara-logic` plugin (MCP tools such as `qortara_gate_validate`) | Qortara Logic | Not in the repo | Available in this environment as a plugin. Its MCP server was not authorized in this session, so its own checks were not run. |
| Community files: `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `GOVERNANCE.md`, issue and PR templates | `/qor-repo-audit` gold standard | **No** | Local score 4/12; GitHub community profile 50% |

**Ledger state.** `qor-logic verify-ledger` fails entries #1–#122 ("hash field labeled but its value matches no recognized form") and marks #123–#208 as tainted by the failed predecessor #122. Entries #2–#78 (61 entries) contain hash values with an obvious sequential hex pattern (for example `a1b2c3d4e5f6a7b8…`) rather than computed SHA-256 outputs. Later entries use a different chain formula (`SHA256(content + "|" + previous)`) from the early ones (`SHA256(content_hash + previous_hash)`). The ledger cannot currently be presented as a verified Merkle chain.

**What scaffolding would bring the repo onto the current framework** (each step needs the owner decisions listed under it):

1. Decide which framework is canonical (D1). If it is Qor-logic or Qortara Logic, retire the `ql-*` bundle and rewrite CLAUDE.md's lifecycle section to the chosen phases.
2. Decide what to do with the ledger (D2), then run `/qor-remediate` or a forward-only `qor-logic reconcile`. Do not reseed over it; the tool itself refuses to.
3. Run `qor-logic seed` to add the missing `.qor/session/.gitkeep` and the `.gitattributes` LF pin (it never overwrites existing files), and `qor-logic init` for `.qorlogic/config.json` (D3).
4. Refresh `docs/GOVERNANCE_INDEX.md`: register the seven unregistered docs and advance its review date.
5. Optionally run `/qor-repo-scaffold` for the missing community files (D4).

## 6. Dead or stale scripts

| Path | Last commit | Problem | Recommendation |
| --- | --- | --- | --- |
| Root `*.bat` (8 files) | 2026-02-15/16 | Hardcoded `G:\MythologIQ\CORE` | **Delete** |
| `core-runtime/run_benchmark.ps1`, `run_e2e_test.ps1`, `run_e2e_test.bat`, `core-runtime/scripts/build_gguf.ps1` | 2026-02-20 to 2026-03-23 | Hardcoded `G:\MythologIQ\CORE` paths | **Delete** or parameterize |
| `testing/scripts/*.sh`, `testing/configs/*.json` | Feb 2026 | Wired to no workflow | **Archive** |
| `tools/eval_gates.ps1` | 2026-02-22 | Reads archived plan gates | **Archive** |
| `scripts/download-models.ps1`, `scripts/download-models.sh`, `core-runtime/scripts/download_models.ps1` | 2026-02-15/19 | Developer tooling that fetches models from the network. Outside the runtime, so it does not break the "Offline" rule, but `core-runtime/scripts/` sits inside the crate directory. | **Keep**, and note in their headers that they are developer tooling; owner may prefer one copy |

## 7. Duplicated or contradictory architecture documents

| Path | Last commit | Issue | Recommendation |
| --- | --- | --- | --- |
| `docs/architecture/CORE_RUNTIME_ARCHITECTURE.md` | 2026-11-14 | Canonical; "last fully reconciled 2026-07-31" | **Keep** |
| `docs/ARCHITECTURE_PLAN.md` | 2026-12-03 | Governance contract, reconstructed 2026-07-08 | **Keep** |
| `docs/CONCEPT.md` | 2026-11-05 | Already carries a "design vision, not a release spec" banner | **Keep** |
| `docs/architecture/V0.6.0_TRADE_OFFS.md`, `SCALABILITY_REMEDIATION_UPGRADE_PATH.md` | 2026-02-18/22 | v0.6.0-era decisions and plans | Marked historical; **archive** |
| `docs/architecture/ADR-006-DEPLOYMENT-STRATEGIES.md` | 2026-02-19 | "Accepted" canary/blue-green ADR for the Veritas CRDs | **Update** with D8 |
| `docs/HONEST_ASSESSMENT.md`, `DEPENDENCY_ANALYSIS.md`, `RUST_ENTERPRISE_ANALYSIS.md`, `RECOMMENDED_MODELS.md`, `TANDEM_EXPERIMENTS_PROPOSAL.md` | Feb 2026 | Superseded by README, SECURITY.md and FEATURE_INDEX | Marked historical; **archive** |
| `docs/README_VERIFICATION.md` | 2026-11-05 | Evidence record for the previous README | **Keep** as a dated record. It no longer describes this README; it is release evidence, so it was not edited. |
| `docs/SYSTEM_STATE.md` | 2026-10-05 | Self-declared point-in-time snapshot | **Keep** (governance artifact) |
| `docs/plan-*.md` (37), `docs/research-brief-*.md` (32) | 2026-07-08 to 2026-12-09 | Qor-logic cycle records cluttering the `docs/` root | **Archive** into `docs/governance/plans/` and `docs/governance/research/` (D5). The ledger cites them by path, so a move needs path updates. |
| `docs/testing/` (12), `docs/analysis/` (3 of 5), `docs/build/` (2), `docs/compliance/SOC2_*`, `docs/security/` (8 of 10), `docs/operations/{CHAOS_RUNBOOK,DEPLOYMENT_TROUBLESHOOTING,PERFORMANCE_BASELINES}.md`, `docs/prompts/GG_CORE.md`, `core-runtime/docs/P2_GATE_CHECKPOINT.md` | Feb–Mar 2026 | v0.5–v0.8 status ("IN PROGRESS", "READY FOR TIER 3", "COMPLETE") written as current | Marked historical; **archive** |
| `docs/COREFORGE Integration Notes.txt` | 2026-02-19 | Notes on a downstream application's integration; space in the file name | **Delete** from this repository (GG-CORE stays standalone) |
| `docs/integration/COREFORGE_PRODUCER_CONTRACT.md` | 2026-11-09 | Producer contract, named for one consumer. Linked from SECURITY-adjacent docs and the release guide. | **Rename** to a consumer-neutral name (D6); the release guide's link would then need an owner-gated edit |
| `docs/USAGE_GUIDE.md` | 2026-11-24 | Header still says "Version 0.9.0 · Updated 2026-10-05" | **Update** the header; content not re-verified line by line |

## 8. README changes

Claims in the previous README that the source no longer supported, and what replaced them:

| Previous claim | Finding | Change |
| --- | --- | --- |
| Rust example used `base_path: "./models"` and `validate_path("qwen…gguf")` | `ModelLoader::validate_path` only accepts paths under `models/` or `tokenizers/` below the base path, so the example would be rejected | Replaced with the compile-tested `load_model_from_path` sequence from `core-runtime/tests/doc_examples.rs` |
| Python example used `base_path="./models"` and `load_model("qwen…gguf")` | Same path rule | Corrected to `models/<file>.gguf` under the base path |
| `advanced` is "not part of the current feature-matrix CI job" | `rust.yml` matrix includes `advanced` | Corrected |
| Strict resource overrides "planned in #194, draft #206" | Implemented in `config_loaders.rs`; #194 is closed | Stated as current behavior |
| Windows: "the consuming host owns process termination" | `stop_signal.rs` handles Ctrl+C and Ctrl+Break on Windows | Corrected |
| Release badge "candidate"; status implied no public tag | `v0.10.0-rc.1` is a published GitHub pre-release (2026-11-05) | Badge and status table updated |
| Drift "tracked in #107"; performance "tracked by #136"; cold-switch PR #211 "draft" | #107 and #136 are closed; PR #211 is closed | References removed |
| Downstream-consumer naming and producer-contract link | Standalone-upstream rule | Removed; process ownership stated generically |
| "Use the stable Rust toolchain" | `rust-version = "1.97"` | MSRV stated |

The new README also adds an explicit "what GG-CORE is not" list, a per-platform containment table taken from SECURITY.md, the full CLI command list from `cli_parser.rs`, and the RC's qualified and unqualified scope from the release support guide.

## 9. Contradictions with `CLAUDE.md` and `SECURITY.md`

**SECURITY.md**

1. The OWASP table row "LLM10 Model Theft" says "sandbox not daemon-applied". The same document's posture table, and `core-runtime/src/sandbox_boot.rs`, show that `serve` applies the sandbox at startup on Linux and Windows. The row is stale. Fixing it is a wording change to a security document, left for the owner.
2. `docs/RELEASE_SUPPORT_AND_MAINTENANCE.md` (release document, not edited) says no public `v0.10.0-rc.1` tag or release had been published. The tag and a GitHub pre-release exist since 2026-11-05.

**CLAUDE.md**

1. Its lifecycle table names `/ql-bootstrap`, `/ql-audit`, `/ql-implement`, `/ql-verify` (A.E.G.I.S.). The repository has used `qor-*` S.H.I.E.L.D. artifacts since 2026-07-08, and `/ql-verify` does not exist in `.claude/commands/` (the bundle has `ql-validate` and `ql-substantiate`).
2. It says to check `docs/META_LEDGER.md` for lifecycle status. The ledger fails chain verification (§5).
3. Its "Current Structure" lists `models/ … hot swap` and `memory/ … GPU`, which the RC does not qualify, and omits `sandbox/`, `security/`, `k8s/`, `deployment/` and `shim/`.
4. "Pure compute, no business logic" sits beside `src/k8s/`, `src/deployment/` (canary, blue-green) and `src/ab_testing/` inside the runtime. These are not the named forbidden modules, but the August repository review raised the same scope question (M5) and it has no ADR.
5. No forbidden modules (`auth/`, `vault/`, `synapse/`, `plugins/`, `network/`) or forbidden dependencies (`reqwest`, `hyper`, WebSocket, traversal crates) were found.

## 10. Owner decisions (2026-12-17)

The owner answered D1–D8 on 2026-12-17 and approved the deletions and moves in §11.

| ID | Decision | Done in this change |
| --- | --- | --- |
| D1 | **Qortara Logic is canonical.** | `ql-*` bundle archived; CLAUDE.md governance section rewritten; Qortara repository preparation applied (below) |
| D2 | Preserve the existing Merkle ledger as it is and start a new genesis. | `META_LEDGER.md` moved byte-for-byte (same Git blob `45ae2a7`) to `docs/archive/governance-legacy/`; empty `.qortara/ledger.jsonl` and `.qortara/shadow.jsonl` created as the new genesis |
| D3 | `qor-logic seed` and `qor-logic init` are not relevant. | Not run; the `qor:seed` block was removed from `.gitignore` |
| D4 | Community files come from the Qortara preparation defaults. | `GOVERNANCE.md` and `AGENTS.md` added. The preparation kit (0.1.0a1) has no CONTRIBUTING or Code of Conduct template, so none was added |
| D5 | Archive anything not specifically relevant to current work. | See §11 |
| D6 | CoreForge will consume GG-CORE; the repository need not name it. | Removed from live docs, source comments and CLAUDE.md. Residual references are listed below |
| D7 | License stays Apache-2.0. | `LICENSE` copyright line now reads "Copyright 2024-2026 MythologIQ Labs, LLC" |
| D8 | Remove Hearthlink and Veritas names, including the Kubernetes rename. | Done (below) |

**Qortara Logic preparation.** `qortara_repository_prepare` (kit 0.1.0a1, digest `sha256:cdcbb75e…3ac8`, profile public / solo / invited) produced the files below. Each created file matched its kit SHA-256 and byte count. Root files are pinned to LF in `.gitattributes` so the digests hold on every host.

| Path | Action |
| --- | --- |
| `.qortara/.gitignore`, `.qortara/ledger.jsonl`, `.qortara/shadow.jsonl` | Created from the kit (new genesis; the journals start empty) |
| `AGENTS.md` | Created from the kit (Qortara governed-work routing) |
| `GOVERNANCE.md` | Created from the kit with the owner's three answers on roles, decisions and amendments, attributed to MythologIQ Labs, LLC as sole maintainer |
| `CLAUDE.md` | Kit managed section appended once; section digest verified |
| `SECURITY.md`, `ARCHITECTURE_INDEX.md`, `docs/README.md` | Kept as owner documents (the kit never overwrites). `ARCHITECTURE_INDEX.md` now routes to `docs/README.md` as the owner register, and `docs/README.md` registers the five `docs/architecture/` pages |

Open owner actions that the kit reports and this change does not settle:

- **Architecture acceptance** of the registered owner pages under Qortara Logic: NOT_ESTABLISHED.
- **Native checks** (`qortara check repository-documents`, `architecture-index`, `all`): NOT_RUN. The native `qortara` CLI and its runtime are not published to customers (the hosted service reports `publication: NOT_PUBLISHED`), and the installed Qortara Logic plugin (0.2.0) is hosted-only, so it has no local `qortara_repository_inspect` server. Under [AGENTS.md](../AGENTS.md) the CLI is optional: a missing CLI holds only recording or sealing lifecycle gates and release claims that need a seal; it does not block other work.
- **Hosted checks, run 2026-12-17** (results are `PARTIAL_EVIDENCE_NOT_A_PASS`: caller-supplied text, not bound to a commit, no host readback):
  - `qortara_repository_prepare file=validate` first found two structural defects: `SECURITY.md` had no **Response** section, and `ARCHITECTURE_INDEX.md` linked architecture pages directly instead of routing through the owner register. Both are fixed; the rerun reports `candidate_structural_pass: true`, 5 registered owner pages and an intact `.qortara/` footprint. Architecture page bodies were sent as excerpts; only their paths and titles were checked.
  - `qortara_chain_verify` on the empty ledger: `block`, "no events: an empty chain is not evidence". This is expected for a new genesis; it proves no past approvals.
  - `qortara check all` has no hosted path and stays NOT_RUN.
- **MAINTAINERS.md roster**: NOT_ESTABLISHED; the hosted kit cannot create it.
- **SECURITY.md** keeps its existing reporting channel (GitHub private vulnerability reporting). Its new **Response** section names the repository owner as triage owner, taken from `GOVERNANCE.md`; the owner should confirm that and the supported-versions policy.
- **Agent merges vs. `GOVERNANCE.md`**: resolved. The Decisions section said the repository owner reviews and merges pull requests, a rule an agent wrote and the owner never requested. On 2026-12-17 the owner told an agent to merge PRs it had reviewed and found ready (#328, #329, #330 were merged that way). On 2026-12-18 the owner corrected Decisions in PR #331: an agent may merge a reviewed pull request that passes all required checks when the owner has directed it to. Tags, releases and publication still require the #130 owner gate.
- **CONTRIBUTING.md / CODE_OF_CONDUCT.md**: not produced by the kit; add later if the owner wants them.

**Kubernetes rename (D8).** All CRDs now use group `gg-core.io`, matching the Rust types in `core-runtime/src/k8s/types.rs`:

| Before | After |
| --- | --- |
| `veritascanaries.veritas.hearthlink.ai`, kind `VeritasCanary`, short name `vcan` | `ggcorecanaries.gg-core.io`, kind `GgCoreCanary`, short name `ggcan` |
| `veritasenvironments.veritas.hearthlink.ai`, kind `VeritasEnvironment`, short name `venv` | `ggcoreenvironments.gg-core.io`, kind `GgCoreEnvironment`, short name `ggenv` |
| `GgModels.veritas.io` (invalid upper-case plural), kind `GgModel` | `ggcoremodels.gg-core.io`, kind `GgCoreModel` (matches the existing RBAC rule) |
| `GgRuntimes.veritas.io`, kind `GgRuntime` | `ggcoreruntimes.gg-core.io`, kind `GgCoreRuntime` |
| Helm templates: kinds `GGCORECanary` / `GGCOREEnvironment`, group and labels `gg-core.hearthlink.ai/*` | `GgCoreCanary` / `GgCoreEnvironment`, `gg-core.io/*` |
| Example namespace `veritas-system`, log path `/var/log/veritas` | `gg-core-system`, `/var/log/gg-core` |
| Example HPA metrics `veritas_inference_queue_depth`, `veritas_request_latency_p99` | `core_queue_depth` (the gauge the runtime exports), `core_inference_latency_ms_p99` |
| Example `VERITAS_*` environment variables | Removed. The runtime reads none of them; it reads `GG_CORE_*` |

Renaming labels changes deployed selectors and CRD names, so an existing cluster install would need its resources recreated. The chart is not qualified ([#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164)). Helm is not installed on this host, so the templates were not rendered locally; the YAML in `k8s/crds`, `k8s/examples` and the Helm example values parses, and `scripts/qualification/helm_k8s_security_matrix.sh` asserts no renamed names. CI's `helm-k8s-security` job renders the chart.

Other Hearthlink/Veritas removals: the logo `HEARTHLINK-CORE.png` (deleted), the test pipe name in `core-runtime/tests/ipc_server_test.rs` (`gg-core-test-…`), "Veritas shim" in `ARCHITECTURE_PLAN.md`, `FEATURE_INDEX.md` and `CORE_RUNTIME_ARCHITECTURE.md` (now "rate-limit shim"), the Helm repo alias in `docs/review/OPERATOR_EXPERIENCE.md`, and the rebrand note in `ROADMAP.md`.

**Residual references, by design.**

| Where | Why it stays |
| --- | --- |
| `docs/archive/**` | Preserved historical records, including the legacy ledger |
| `CHANGELOG.md` | Release chronology; release documents are owner-gated by [#130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130) |
| `docs/integration/COREFORGE_PRODUCER_CONTRACT.md` (file name and body) | The RC's verified producer contract, linked from the owner-gated `docs/RELEASE_SUPPORT_AND_MAINTENANCE.md` and `docs/README_VERIFICATION.md`. Renaming it would break or require editing those documents. Proposed for the next owner-gated release-doc pass: rename to `PRODUCER_CONTRACT.md` and neutralize the consumer name |
| `docs/integration/*_EVIDENCE.md`, `*_BENCHMARKS.md`, `docs/release/WINDOWS_PORTABLE_RUNTIME.md` | Evidence records that name the build VM they ran on |
| Other `docs/integration/*_PLAN.md` / `*_AUDIT.md` | Dated process records for specific issues |

## 11. Deletions and moves (approved and done)

**Deleted**

```text
HEARTHLINK-CORE.png
protoc.zip
readme.txt
benchmark_status.txt
bin/protoc.exe
bin/ninja.exe
include/google/protobuf/  (12 .proto files)
bench_full.bat  bench_ipc.bat  bench_memory.bat  build_full.bat
build_gguf.bat  check_build.bat  test_gguf.bat  test_optimizations.bat
core-runtime/run_benchmark.ps1
core-runtime/run_e2e_test.ps1
core-runtime/run_e2e_test.bat
core-runtime/scripts/build_gguf.ps1
docs/COREFORGE Integration Notes.txt
```

**Untracked and ignored:** `.claude/settings.local.json`.

**Archived** (index in [archive/README.md](archive/README.md); contents unchanged except relative links, which were updated so they still resolve from the new location; the legacy ledger is byte-identical)

```text
docs/{META_LEDGER,SHADOW_GENOME,SYSTEM_STATE,GOVERNANCE_INDEX,BACKLOG}.md
                                       -> docs/archive/governance-legacy/
docs/plan-*.md (37), docs/runbook-merge-integration-sequence.md
                                       -> docs/archive/governance-legacy/plans/
docs/research-brief-*.md (31)          -> docs/archive/governance-legacy/research/
.qor/gates/                            -> docs/archive/qor-gates/gates/
.agent/staging/ (all)                  -> docs/archive/agent-staging/
.claude/ ql-* bundle (agents, commands, docs, hooks, improvements, templates,
         manifest.json, README.md, INSTALL.md)
                                       -> docs/archive/qorelogic-aegis-bundle/
plans/, tools/eval_gates.ps1           -> docs/archive/plans/
testing/{configs,scripts,docs}         -> docs/archive/testing-harness/
docs/testing/, docs/build/, docs/analysis/, docs/compliance/, docs/prompts/,
docs/security/ (8 historical reports), docs/operations/{CHAOS_RUNBOOK,
DEPLOYMENT_TROUBLESHOOTING,PERFORMANCE_BASELINES,INCIDENT_RESPONSE}.md,
docs/architecture/{V0.6.0_TRADE_OFFS,SCALABILITY_REMEDIATION_UPGRADE_PATH}.md,
docs/{HONEST_ASSESSMENT,DEPENDENCY_ANALYSIS,RUST_ENTERPRISE_ANALYSIS,
      RECOMMENDED_MODELS,TANDEM_EXPERIMENTS_PROPOSAL}.md,
docs/review/{REPO_REVIEW_2026-08-11,V0.6.0_OUTSIDER_REVIEW}.md,
core-runtime/docs/P2_GATE_CHECKPOINT.md
                                       -> docs/archive/docs/ (same sub-paths)
```

The newest research brief (`research-brief-speculative-decoding-draft-model-2026-12-09.md`) is current work and moved to `docs/research/` instead. Live documents that cited archived paths (`FEATURE_INDEX.md`, `ARCHITECTURE_PLAN.md`, `ROADMAP.md`, the ADR-007 pages, `CORE_RUNTIME_ARCHITECTURE.md`) now point to the archive.

## 12. Changes made

First commits (before the owner decisions):

- `README.md` rewritten (§8).
- 45 stale documents given a dated "Historical document" banner, inserted byte-for-byte.
- All 251 broken relative links repaired.
- This audit.

After the owner decisions: everything in §10 and §11, plus a rewritten `docs/README.md` (owner register, current documents, archive) and `ARCHITECTURE_INDEX.md`. A repository-wide check finds no broken relative Markdown links.

Not changed: release, RC and acceptance evidence (`docs/RELEASE_SUPPORT_AND_MAINTENANCE.md`, `docs/release/`, `docs/qualification/`, `docs/review/RC_*`, `docs/integration/*EVIDENCE*`, `docs/README_VERIFICATION.md`, `CHANGELOG.md`), `.github/workflows/**`, `SECURITY.md`. Source changes are limited to two doc comments and one test pipe name; nothing was compiled locally (Windows Application Control blocks Cargo build scripts on this host), so CI is the compile check.
