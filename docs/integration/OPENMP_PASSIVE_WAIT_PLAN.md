# Passive OpenMP wait after stop: plan (#184 D2)

**Status:** PROPOSED (Revision 2), NOT IMPLEMENTED. Submitted for formal L2 plan audit. Risk L2 (runtime behaviour on the inference path). Needs the
project's plan audit and an independent review before any source change. Grants no release,
merge or qualification authority. D2 thresholds and the confirmed-quiet definition are unchanged.

## Observed defect

The GGUF backend is built with llama.cpp's OpenMP CPU path (`llama-cpp-2` default feature
`openmp`; MSVC `vcomp140.dll` on Windows, `libgomp` on Linux). After a parallel region ends, the
OpenMP runtime keeps its worker threads spinning for a block time before they sleep. When a
request is stopped, the backend observes the stop within 0.4-32 ms and releases the worker
within 2-4 ms (traced S3/S4), but the process keeps burning CPU while those threads spin.

D2 measures from Stop through confirmed CPU quiescence, including both 100 ms confirmation
intervals (owner decision 2026-12-21). Spinning after the stop therefore counts against the
decode/stream limit (p95 <= 300 ms, max <= 500 ms) and is real CPU the stopped request still costs.

Evidence (DIAGNOSTIC, host, Qwen2.5-0.5B Q4_K_M, harness ac963d5d / 865ef7ac):
- `d2-pilot2-ac963d5d`: auto threads, first 100 ms interval after a decode stop used 550-800 ms of
  CPU (about 7 cores), then quiet.
- `d2-diag-omp-passive-ac963d5d`: the same cell with `OMP_WAIT_POLICY=PASSIVE` used 0-125 ms,
  with unchanged throughput (6.7 s vs 6.6 s for the fixed prompt).
- `omp-eval-865ef7ac-{default,passive}`: full 2x3 matrix, 3 reps each; see the table below.

Full matrix, 3 reps per cell, CPU used in the first ~108 ms sampling interval after the stop
(ms, per observation) and confirmed-quiet time (ms). Full per-metric table:
`omp-eval-865ef7ac-default/omp_table.md`.

| Cell | Decode first-interval CPU, default -> passive | Stream first-interval CPU | Decode/stream confirmed quiet, passive | Throughput median, default / passive |
|---|---|---|---|---|
| 8K, auto threads | 641-766 -> 0-78 | 703-891 -> 16-125 | 220-344 | 6682 / 6820 ms |
| 8K, 2 threads | 94-125 -> 0-31 | 109-125 -> 31 | 235-343 | 16287 / 16096 ms |
| 8K, 1 thread | 16 -> 16 | 16-31 -> 16-31 | 327-332 | 41361 / 39437 ms |
| 16K, auto threads | 656-703 -> 0-31 | 656-781 -> 16 | 218-339 | 6668 / 6423 ms |
| 16K, 2 threads | 109-125 -> 0-16 | 125 -> 16-47 | 219-343 | 16152 / 15927 ms |
| 16K, 1 thread | 16-31 -> 16-31 | 31 -> 16-31 | 327-343 | 40722 / 31218 ms |

Passive waiting removed almost all post-stop spinning, cut prefill post-stop CPU by roughly half
with auto threads, and was not slower in any cell. The 16K single-thread default throughput
(40.7 s vs 31.2 s) is an outlier that needs a repeat before any performance claim.
Confirmed quiet for decode/stream stays mostly at ~330 ms even with passive waiting. The
in-flight token still uses 16-31 ms of CPU in the first interval, over the 15 ms quiet
threshold, so with ~108 ms intervals and two confirmation intervals, values below ~220 ms
cannot occur and ~330 ms is typical. Passive waiting is necessary but not sufficient: D2
decode/stream also depends on the revised measurement harness.

## Revision 2 (2026-12-21): response to the advisory L2 review on #184

Revision 1 proposed setting `OMP_WAIT_POLICY` inside `main`. The advisory review found that this
does not establish initialisation order. That is correct, and Revision 1 is withdrawn:
`vcomp140.dll` is a load-time import of `gg-core-cli.exe`, and `libgomp` reads its environment in
a library constructor. Both can initialise before `main` runs, so an in-process write cannot be
shown equivalent to a value inherited at process creation. Revision 2 makes no
process-global environment mutation in the daemon or in any embedder.

| Advisory finding | Revision 2 response |
|---|---|
| 1. Initialisation order | The policy is set only **before spawn**, by the launcher or supervisor that starts the daemon. Safe boundary: the child's environment block at `CreateProcess`/`execve`. No in-process write. |
| 2. Daemon scope and logging | No change to `main`, command dispatch, Tokio settings, sandbox order, shutdown or exit handling. The `serve` path reads `OMP_WAIT_POLICY` once and reports a closed enum: `absent`, `passive`, `active`, `other`, or `non_unicode`, plus `origin=inherited` or `absent`. The raw value is never logged. The report comes from the serving process (startup log line and status), not from `version`. |
| 3. Throughput ratios | The 8K 1-thread (1.049) and 16K 1-thread (1.304) results are kept and **no speed-up is claimed**. The policy comparison is separate from R6 (trace on/off). It uses paired ABBA trials, at least 5 pairs per cell, with identical fixtures and host load recorded. CPU is compared over a common fixed window after the stop (0-300 ms from the stop, summed from the rolling-v2 raw samples), not the first poll of different samplers. |
| 4. Native proof and rollback | Required native controls are listed below. Any failed control reverts the launcher default and rebuilds from the pinned baseline. No automatic retry, inherited acceptance, signing decision or release authority. |

## Proposed change (Revision 2)

1. `packaging/qwen4-dev/scripts/Start-GgCore.ps1`, and the documented supervisor contract
   (`docs/operations`): when the operator has not set `OMP_WAIT_POLICY`, the launcher sets
   `PASSIVE` in the child environment it spawns. An explicit operator value, including an empty
   value, is passed through unchanged. The launcher records `requested=passive origin=launcher`
   or `origin=operator` in its own log without echoing other values.
2. `core-runtime` serve path (L2 source change, a few lines plus tests): report the observed
   policy enum and origin as described above. Read-only; no behaviour change.
3. Embedders (Rust, C FFI, Python) own their process environment. Document the recommendation;
   GG-CORE mutates nothing in a host process.
4. Follow-up investigation, not part of this change: building ggml with its own threadpool
   (no OpenMP, `poll = 0`) would make the policy a source-level parameter instead of
   environment-dependent. It needs a separate plan, throughput study and D4 dependency review.

## Native controls (pre-stated, per context x worker cell, on Windows and Linux)

- C1 launcher default (variable absent): post-stop CPU over 0-300 ms matches explicit PASSIVE
  within the pairwise variation of the ABBA trials, and the daemon reports `passive/inherited`.
- C2 explicit `ACTIVE` is preserved: the daemon reports `active/inherited` and post-stop CPU matches
  the default runtime behaviour.
- C3 clean idle (no CPU above the 15 ms per 100 ms quiet rule over 5 s idle) and recovery
  requests succeed after every stop.
- C4 uncancelled throughput: median ratio vs ACTIVE within 0.97-1.03 per cell over >= 5 ABBA
  pairs; outside that band is REVIEW, not a pass, and is never reported as a speed-up.
- C5 non-OpenMP builds (macOS Metal, any build without the `openmp` feature) behave identically
  with and without the variable.
- R1-R8 unchanged; D2 thresholds and the two 100 ms confirmation windows unchanged.

## Revision 1 tests and acceptance (superseded by the native controls above)

- Unit: the policy resolver returns `PASSIVE` when absent and leaves `ACTIVE`/`PASSIVE`/other
  explicit values untouched; runs without mutating the test process environment.
- Function-size, file-size and nesting razor; clippy `-D warnings`; full lib tests.
- Native diagnostic (same harness, same model, every context x worker cell, >= 3 reps):
  first-interval post-stop CPU for decode/stream falls to the PASSIVE-env level; uncancelled
  throughput median ratio vs default within 0.97-1.03 per cell (R6-style); R1-R8 unchanged.
- The D2 30-rep campaign stays on HOLD until the revised measurement harness lands; this
  change alone does not claim D2 compliance (100 ms sampling still quantises confirmed quiet).
- Linux: confirm `libgomp` honours the variable on the seccomp daemon (CI or VM run); macOS
  builds without OpenMP are unaffected.

## Risks

- Passive waiting can add wake-up latency between parallel regions. Throughput is measured per
  cell above, but small-batch decode latency on other hosts needs the same check.
- A host that already sets `OMP_WAIT_POLICY` keeps its value; receipts must record it.
- Does not address prefill-deadline observation lag (up to ~0.8 s at 1 thread), which is chunk
  granularity, not spinning.
