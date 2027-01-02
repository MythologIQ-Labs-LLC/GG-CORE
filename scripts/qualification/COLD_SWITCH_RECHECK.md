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

## Opt-in same-process reclamation baseline

The old screen checks that transition windows exist; a stable window alone says
nothing about whether a model's memory was released. The optional
`--empty-baseline` mode of `cold_switch_native.py` adds an independent,
comparable measurement in the **same daemon PID**, without changing runtime
source or the default preloaded experiment.

For an operator-authorized future Windows native run only:

```text
python -B scripts/qualification/cold_switch_native.py EXE NEW_RUN_DIR NEW_OUT_DIR LOW_GGUF HIGH_GGUF 10 --empty-baseline
python -B scripts/qualification/cold_switch_recheck.py NEW_OUT_DIR
```

This mode requires at least ten declared round trips and fresh, disjoint run
and output directories, outside the supplied artifact paths. It starts
`serve` without a preload and the normal authenticated CLI/Job Object cap
remain in effect. It performs exactly one low-model warm-up load, real short
and long greedy inference, bounded unload, then loads low again for the
existing round-trip, drain-refusal, failed-target and unload journey. No
automatic workload retry. Empty windows have a successful live check,
empty exact model roster and not-ready CLI result on both boundaries.
Each empty window has 30 seconds of sampling, with no harness model operation
inside the window:

1. Cold empty: after daemon startup, before any load.
2. Warm empty: after the low model has served both real prompts and successfully
   unloaded; a different handle must identify the subsequent low-model load.
3. Final empty: after the ten round trips, the failed-target recovery, final
   unload and no-resident probes.

The warm empty window distinguishes first-use/runtime context residency from
incremental residue across the measured experiment. New OS memory samples
carry daemon PID, process-creation time and total handle count; every row
must bind to the same process identity. The sampler's clean exit, exact
executable digest before/after, active Job Object and previous custody
checks remain part of the observation. A handle-count delta does **not**
identify specific leaked model handles or mapped pages.

Read-only replay adds a `memory_baseline` section without changing legacy
receipt interpretation:

- `NOT_RECORDED`: legacy archive without this experiment. No upgraded evidence.
- `INCOMPLETE`: missing/mismatched time boundaries, producer/collector/process
  identity, coverage, warm inference, load/unload lifecycle or warmed VRAM.
  An opt-in receipt cannot screen CONSISTENT in this case.
- `OBSERVED`: covered comparable windows, not an acceptance or proof that
  tolerance is met. `reclamation_proven` is **always false**.

For commit/private bytes, working set and total process handles, the report
retains count/min/median/max/last in each window, exact median differences
(`final_minus_cold`, `final_minus_warm`), and per-tier resident drift.
The per-tier samples use a six-second interval ending a second before the
next switch, after the preceding switch and inference probes completed.
Each tier is compared to itself, never low against high. CPU sample
coverage requires no gap over 1,000 ms. On GPU runs the existing PID-bound
dedicated-memory series must cover both warm and final windows and each tier
window (no available-reading gap over 2,500 ms). The intervals are
measurement-cadence controls, **not** performance or reclamation thresholds.
A cold GPU reading can legitimately be unavailable before first-use CUDA
initialization; preserve null rather than infer zero. Negative and positive
deltas are both reported without classifying them as a leak or a pass.

The mode and added PowerShell sampler fields have not been executed natively
as part of source-only development. No new GPU allocation is authorized.
Retain exact binary provenance/signature, native CPU/GPU qualification,
cross-family and GGUF↔ONNX transitions, true file/mapping release, independent
acceptance and owner-approved reclamation bounds. Even an OBSERVED baseline
does not establish these. No release, branch promotion, or issue closure is
implied.
