# #289 bounded adaptive admission experiment

**SYNTHETIC_ADAPTIVE_HOST_IO_ONLY.** Continues the packed-range laboratory at
`0e3fa2dc56608c6f924d20c1e0cb822f33313c9c`, which demonstrated that an
unconditional previous-row prefetch displaced demand-ready work but increased
actual read traffic and total cooperative work. This successor tests a simple,
conservative risk limit instead of promising a faster policy. All changes are
under research/magnitude. No native inference, shipped API, model weights,
device allocation, dependencies, CI, release or convergence ref changed.

## Admission contract

- For each raw layer, retain the two most recent **completed** route rows,
  never any future/current expert IDs. Admit only their intersection, ordered
  as in the most recent row. Cold start and no intersection mean no speculation.
  Historical row width, layer count and total route rows remain bounded by the
  pinned synthetic trace parser/lab.
- Reserve all projected speculative payload bytes against both the existing
  resident-minus-demand-reserve cap and a global **non-replenishing** risk
  escrow. In the experiment the allowance is 128 KiB (two 64 KiB experts).
  Successful guesses release unused escrow but cannot earn more than the
  original allowance. With no affordable whole extent, stop issuing guesses;
  demand is never denied because of speculative budget exhaustion.
- Before admission, require projected whole-extent chunk steps plus a digest/
  publish step to fit the idle-step allowance. This is a lower estimate if
  the OS returns short reads, not a completion guarantee. The hard cooperative
  window is still at most ten steps per route row. On expiration cancel queued
  and partial speculative transfers before revealing current demand. Failed
  speculative transfers abort the experiment rather than automatically retry.
- Settle only after the entire ordered demand row is consumed from verified
  resident bytes. Charge actual excess OS read bytes for that row (total read
  bytes minus exact demanded extent bytes, with empty residency per row).
  Complete wrong predictions and partial-copy discard both count. Actual
  excess must fit the pre-admitted full-extent escrow and cumulative allowance;
  otherwise fail closed. Check aggregate byte ledger and zero residual payload.
  This accounting relies on the laboratory's deliberate empty-residency row
  boundary. It is **not** a general native-cache waste derivation.
- Existing immutable range manifest, positional reads, digest/identity checks,
  separate scratch/reservations and demand-first scheduler remain unchanged.

No history tuning to challenge results. Compare the original mixed route and
three explicitly defined challenge shapes (stable then change, disjoint
alternation, repeating phase shifts). Each policy starts with empty history
for each shape and is run in forward/reverse order against the same bytes and
exact route hash. These are designed adversarial synthetic controls, not
representative traces or statistically independent performance samples.

## Deterministic model-free receipt

```sh
python -B -m unittest discover -s research/magnitude -p 'test_*.py'
python -B research/magnitude/expert_replay.py --self-test
python -B research/magnitude/adaptive_spec_lab.py > adaptive-replay.json
```

72/72 unit checks (12 new), 11/11 logical simulator checks, nine scratch-only
mutations rejected: confirmation length, risk admission, projected step cap,
intersection, excess-read accounting, future oracle, settlement bound, partial
cancellation and silent prefetch failure. Positive controls used real
`os.preadv` calls, including deliberately short reads; failure control
injects a zero-length read and requires terminal refusal. Two executions
produced byte-identical deterministic receipts. No timestamps are included.

[adaptive-spec-lab-results.json](adaptive-spec-lab-results.json),
SHA-256 `3a7764a731c36ef043ed120eec77cbc156b77f0c985fbaa8f4403b1f9507f3bd`.

Python 3.12.16, Linux model-free scratch executor. The synthetic oracle and
both orders of all three policies matched every case exactly. No native Windows
or user workstation test was performed.

| Case | Policy | Ready hits | Demand-ready steps | Idle-work steps | Total steps | OS read bytes | Excess read bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Original mixed | Demand-only | 0 | 120 | 0 | 120 | 1,572,864 | 0 |
| | Previous-row | 16 | 40 | 100 | 140 | 1,835,008 | 262,144 |
| | Adaptive | 1 | 115 | 15 | 130 | 1,703,936 | 131,072 |
| Disjoint alternation | Demand-only | 0 | 160 | 0 | 160 | 2,097,152 | 0 |
| | Previous-row | 0 | 160 | 140 | 300 | 3,932,160 | 1,835,008 |
| | Adaptive | 0 | 160 | 0 | 160 | 2,097,152 | 0 |
| Repeating phase shifts | Demand-only | 0 | 160 | 0 | 160 | 2,097,152 | 0 |
| | Previous-row | 16 | 80 | 140 | 220 | 2,883,584 | 786,432 |
| | Adaptive | 0 | 160 | 10 | 170 | 2,228,224 | 131,072 |
| Stable then change | Demand-only | 0 | 160 | 0 | 160 | 2,097,152 | 0 |
| | Previous-row | 24 | 40 | 140 | 180 | 2,359,296 | 262,144 |
| | Adaptive | 8 | 120 | 50 | 170 | 2,228,224 | 131,072 |

Across the four deterministic controls adaptive admission limits extra read
traffic and total work versus the unconditional prior-row policy. This comes
at a pronounced cost in ready hits and does **not** beat the demand-only
baseline in total work or read traffic in any case. On the disjoint control it
ties demand-only and completely suppresses prefetch. Phase shifts exhaust
risk quickly; after two misses the global allowance does not recover. That
is a deliberate fail-safe, but an obvious opportunity for a future measured
bounded-recovery design; no production parameter is recommended. Idle-work
steps are counted, not assumed free or overlapped with native compute.
These are actual application-level read/copy byte counts, not physical NVMe
traffic, not PCIe/GPU counters and not performance/latency results. OS page
cache is uncontrolled; Python/object overhead is not included in payload
caps. Native memory parity, per-model accuracy, device scheduling, workload
capture and end-to-end benefit remain NOT_RUN.

## Qualification and governance

The repository root governance/security and architecture routing were read
at the branch parent. Remote Qortara document/architecture evaluation over
four pinned documents is PARTIAL_EVIDENCE_NOT_A_PASS: document section
structure passed; inventory, journals, architecture owner-page coverage and
owner authentication were not established. Full hosted request exceeded
the request-size limit; native repository/architecture/aggregate checks
NOT_RUN (native CLI unavailable). No lifecycle seal, formal independent
review, owner acceptance of architecture pages or production claim. Ordinary
isolated research only; issue #289 remains open.
