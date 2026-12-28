# Cold-switch archive prerequisite (#137 / #50)

This is a read-only DEV-RUN consistency screen, not a qualification gate. It
complements the existing cold-switch summary, which is retained unchanged.
Run on any Python host, with no daemon or model, using:

```text
python -B scripts/qualification/cold_switch_recheck.py DIRECTORY
```

The directory must contain the original `cold-switch.json` and
`memory-switch.jsonl`. Match the two reported SHA-256 digests to the original
run's independently archived manifest. A matching digest does not establish
provenance, host identity, signature validity or custody. The embedded summary
is not trusted; checks are derived from those two files. No files are changed.

- CONSISTENT (exit 0): all model-free diagnostic checks passed.
- REVIEW (exit 1): at least one observation is missing or inconsistent.
  Older receipts lack client timestamps, unload timing, status reconciliation,
  or the declared round-trip count and must not be upgraded by inventing them.
- INVALID (exit 1): unreadable or structurally invalid evidence, including
  duplicate JSON fields or repeated/out-of-order memory timestamps.

The collector now requires an empty output directory, checks staged files
against the supplied input digests, records client operation start/finish
times and daemon PID, captures switch-status after inference checks, and
samples 30 seconds after unload. The default number of round trips remains a
three-trip bring-up; a consistency run must declare at least ten complete
round trips, as required by the existing OD-8 minimum.

The screen checks prompt-specific greedy references, exact CLI phase/exit
codes, unique operation IDs, post-probe CLI status reconciliation, client-side
request overlap, the CLI-reported drain timeout and unchanged source handle,
Job Object limit/peak and private/working-set windows, and (with GPU layers)
PID-matched VRAM sample coverage. An unsuccessful inference records the
observed CLI error; it does not establish the reason for refusal. Client
overlap does not prove a server-side request lease; poll events are transitions,
not continuous truth, and the journal's ready=false is deliberately distinct
from successful inference. The private/working-set windows and GPU bracketing
reuse existing report functions; the unload observation reuses the adaptive
D6 recheck's timing window. No new reclamation or performance threshold is set.

This screen never asserts GPU acceleration, no overlapping resident allocations,
release or rollback correctness, hash-verified rollback, integration security,
cross-family or GGUF/ONNX coverage, quality or production readiness. The
operator must still provide candidate-bound native evidence, the required
transition matrix, independent custody and review, and all existing acceptance
criteria. This work does not change any runtime, build, or release policy.
