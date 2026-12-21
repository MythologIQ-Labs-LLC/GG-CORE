# Plan: pre-bound resident must prove its policy-tier identity (#137, #50)

Risk grade: **L3** (custody and evidence binding for automatic model switching).
Branch `fix/137-prebound-tier-identity` from `int/289-delivery` at `e06a28db`.

## Defect

`core-runtime/src/models/adaptive_executor_facts.rs`, `ensure_bound`, returned the
resident's `ModelSource` unchanged whenever it already carried an artifact set:

```rust
if source.artifact_set.is_some() || !state.begin_binding(handle) {
    return Some(source);
}
```

The tier checks below that line (the resident id names a policy tier, the tier has a
boot-verified inventory, and the source's path and SHA-256 are that tier's) therefore
ran only for unbound sources. `tier_evidence` then looked up the resident tier's
evidence by `source.artifact_set_sha256()`.

An operator-loaded model that is pinned to *some* artifact set (`models load --id low
--artifact-manifest P --artifact-sha256 H`) but is not the tier's pinned weights or
inventory was treated as tier `low` with the evidence of whatever set it carried.
The controller could then plan a switch, or decline one, on evidence that belongs to
a different model. A switch target is still loaded through the coordinator with that
tier's path and digest (`request_for`, digest enforced by the coordinator); its artifact
set is re-bound at the next evaluation. Unpinned bytes cannot become the target. A
mislabelled resident can, however, steer the decision, and this was the only path where
tier evidence was attributed without the identity check.

Pre-bound sources arise from `models load` with a pin, an IPC switch target with a pin,
coordinator rollback (restores the recorded set) and, in steady state, every evaluation
after a successful bind. The predicate therefore runs on every evaluation. The reachable
attack is `--id low` with another tier's self-consistent path, digest and inventory, or
the tier's weights under a different inventory.

Preconditions: authenticated operator authority (local IPC token) and an adaptive
policy enabled by the daemon owner. No remote path.

## Change

1. One identity predicate for the resident: tier exists for the id, its
   `relative_path` and `sha256` equal the source's, and (for evidence) the source's
   artifact-set digest equals the tier's boot-verified binding digest.
2. A pre-bound source whose set is not the tier's boot-verified binding loses the set
   for this evaluation (`ModelSource` clone; the lifecycle record is not changed) and is
   then treated exactly like an unbound source.
3. Unbound handling is unchanged: if the source is the tier's exact path and digest and
   the tier has an inventory, one re-binding attempt per handle through the preparer's
   verified `rebind_artifact_set`; success records the tier's set for that handle.
   Decision (audit condition 4): the tier's own weights under a different inventory fall
   through to this re-binding rather than staying unbound for the handle's lifetime.
   Anything else (another tier's weights, a tier without an inventory, a refused
   re-binding) holds with `MissingEvidence`, the existing fail-closed outcome.
4. Behaviour change: a pre-bound resident of a tier without `artifact_manifest` used to
   get evidence; it now holds, matching how non-resident tiers without an inventory are
   already treated.
5. A warning (`gg_core::adaptive`) once per handle. No new status, IPC or policy field.

No other adaptive, coordinator, loader, admission or queue code changes. Admission
safeguards (operator authority, pinned switch targets, drain-first, budget, dwell,
cooldown, window) are untouched.

## Tests (model-free, real lifecycle and coordinator with the fake preparer)

Sidecar `adaptive_prebound_tests.rs` (`adaptive_executor_tests.rs` is near the 250-line
limit). Every evaluation runs at queue depth 0, the upshift path that consults evidence.

- `--id low` with high's path, digest and inventory: `Held(MissingEvidence)` on repeated
  evaluations, nothing switched, the recorded source keeps its set (record unchanged).
- `--id low` with low's inventory but high's path and digest (defence in depth; the
  loader cannot produce it): `Held(MissingEvidence)`.
- low's weights under a third, low-quality inventory with a refused re-binding:
  `Held(MissingEvidence)` (old code switched on fabricated gain).
- low's weights under an inventory without evidence and an accepted re-binding:
  re-bound to the tier's inventory, then the ordinary switch.
- pre-bound resident of a tier without an inventory: `Held(MissingEvidence)`.
- correctly pre-bound (steady state): switches as before.

Each negative test must fail on the unpatched `ensure_bound`; that run is recorded before
commit. Rollback of a mislabelled resident is unreachable: without evidence no switch starts.

## Validation

- Host (Windows, rustc stable): `cargo fmt --check`; `cargo clippy --all-targets -- -D
  warnings` default and `--features gguf`; full library tests at default features; the
  new tests run once against the unpatched code (negative tests must fail).
- Native: the #137 and #50 Windows runs use a release `gg-core-cli` built from this commit
  (CPU GGUF), signed under the development exception before execution.
- Razor: functions at most 40 lines, files at most 250 lines, nesting at most 3.

## Separate finding (not in this change)

`ModelSource::identity_verified` (`lifecycle_operations.rs:47`) means operator-sourced with
a non-empty digest, not tier identity; `capability_snapshot.rs:103` reports
`custody_verified=true` for a mislabelled resident, and status does not show a tier
mismatch. Track under #137/#50 for a status-surface change.

## Review

- Plan audit (2026-12-21, PASS-WITH-CONDITIONS; conditions folded in above) and code
  review (APPROVE-WITH-NITS; nits applied: missing defence-in-depth test, non-vacuous
  re-binding test, warning wording, test location), each by an agent that did not write
  the change and received only the code and this plan. Independent-agent principal
  mapping is not established in `docs/README.md` (AGENT_PRINCIPAL_NOT_ESTABLISHED), so
  these reviews are advisory and do not satisfy the owner's independent-review gate.
- Not merged to main. Lands on `int/289-delivery` only.
