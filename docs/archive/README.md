# Archive

Everything under `docs/archive/` was moved here on 2026-12-17 by the [repository hygiene audit](../REPO_HYGIENE_AUDIT.md), with the owner's approval. These files are kept for traceability. They describe earlier states of the code, older product names and retired processes, and are **not** a description of what GG-CORE does today. Links inside them were written for their original locations and may not resolve.

For current behavior, read the [README](../../README.md), [SECURITY.md](../../SECURITY.md) and the [architecture index](../../ARCHITECTURE_INDEX.md).

| Folder | What it holds | Originally at |
| --- | --- | --- |
| `governance-legacy/` | The QoreLogic / Qor-logic governance record, preserved byte-for-byte: `META_LEDGER.md` (208 entries; does not verify under current tooling), `SHADOW_GENOME.md`, `SYSTEM_STATE.md`, `GOVERNANCE_INDEX.md`, `BACKLOG.md`, and the `plans/` and `research/` cycle records from 2026-07 to 2026-08 | `docs/` |
| `qor-gates/` | Qor-logic gate artifacts (47 sessions, 2026-07-08 to 2026-08-01) | `.qor/gates/` |
| `agent-staging/` | A.E.G.I.S. and Qor-logic audit reports and plans | `.agent/staging/` |
| `qorelogic-aegis-bundle/` | The QoreLogic A.E.G.I.S. `ql-*` Claude Code command bundle, hooks and templates | `.claude/` |
| `docs/` | v0.5–v0.8 era documents: testing tiers, build notes, analyses, compliance drafts, security reviews, runbooks, early architecture trade-offs, prompts | `docs/` (same sub-paths), `core-runtime/docs/` |
| `plans/` | v0.6.0 and scalability plans, March 2026 security reviews, `eval_gates.ps1` | `plans/`, `tools/` |
| `testing-harness/` | Tier 1–3 shell harness and configs, wired to no workflow | `testing/` |

The governance framework is now Qortara Logic. Its ledger starts a new genesis in `.qortara/ledger.jsonl`; the legacy ledger above is not continued.
