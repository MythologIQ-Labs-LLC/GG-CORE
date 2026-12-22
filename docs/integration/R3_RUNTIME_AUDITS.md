# R3 runtime audits: rollback cause (#137/#50) and OpenMP wait policy (#184)

**Status:** audit record for two L2 plans. Base `int/d1-d8-convergence` at
`73bc4f9ebe96394a09312b2415679623f9afaba7` (remote head verified 2026-12-22 before any change).
This record grants no release, merge, signing, qualification or issue-closure authority.

## Reviewed plans and verdicts

| Plan | Reviewed text | Verdict | Reviewer |
|---|---|---|---|
| Rollback cause R3 | #137 comment 7931410665 + amendment 7931513342, constraints in #137 comment 7932291451 | PASS (plan review only) | Separate AI adversarial reviewer; owner accepted adversarial review as independent review for this case (#137 comment 7932291451) |
| OpenMP wait policy R3 | `docs/integration/OPENMP_PASSIVE_WAIT_PLAN.md` R2 at `75d3e2ea` with the R3 replacement in #184 comment 7932285650 | PASS (plan review only; R2 was vetoed) | Same, #184 comment 7932285650 |

The implementing agent is not an enrolled Qortara principal: AGENT_PRINCIPAL_NOT_ESTABLISHED.
The PASS verdicts are the owner-recorded adversarial reviews above, not the implementer's.

## Governance recording

- Hosted `qortara_gate_validate` (phase `audit`) returned `allow` for both audit artifacts.
  That is PARTIAL_EVIDENCE_NOT_A_PASS: it checks the artifact schema only.
- `qortara gate record audit` and `qortara check all` have no hosted equivalent and the native
  CLI is not installed on this host: **NOT_RUN**. The `.qortara/` ledger (on `main`, genesis
  2026-12-17) is not present on this branch and was not edited. Recording both audits through
  Qortara's own path remains an open owner action before any lifecycle seal or release.

## Binding constraints carried into the implementation

Rollback cause: one verification; a closed cause carried privately from the actual digest
comparison through dispatch, model preparation, transition load and recovery; no global error
slot, message parsing, public error change or custody/rollback change; public signatures kept;
only an optional code on the non-exhaustive `AdaptiveStatusResponse`, read with the snapshot
under one lock; the old conversion omits it; no new dependency; razor limits respected.
Stop for re-review if authorization, custody, rollback semantics or public error types must
change (none did).

Disclosed path finding: the native D6 tamper truncates a **manifest-free** tier, so the failing
comparison is the preparer's pinned-digest check (`transition_preparer.rs`), not
`integrity.rs`. Both are actual digest comparisons and both are attributed. A pin compared with
a manifest's *declared* digest (no bytes hashed) and a manifest size mismatch are not
attributed (`unknown`). This changes no custody, authorization or error type.

OpenMP: launcher/supervisor sets the policy before spawn only; absent becomes PASSIVE, any
operator value (including empty) passes through; parent environment and embedders unchanged; the
serving process reports a closed category and origin, never the value; no in-process write.
Measurement: separate-process observer armed before the cancel on the shared QPC clock, reads at
send and +300 ms, reject either read >2 ms from target or spanning >2 ms, no interpolation; 5
complete ABBA blocks per cell; |median paired difference| <= one measured counter quantum capped
at 15.625 ms; invalid samples or unmeasured resolution REVIEW; host load <= 10 % and pair delta
<= 5 points. Diagnostic only. `e0ff3f26` (`stopCpu300`) is an upper bound only. D2 thresholds,
both confirmation windows and R6 (FAIL) unchanged.

## Outstanding before acceptance

Native arithmetic40 D6 on an eligible **rebuilt** binary showing `target_hash_mismatch`; native
C1-C5 OpenMP controls with the observer (Windows and Linux); signed GPU evidence; Qortara ledger
recording; adversarial acceptance review of the implementation.
