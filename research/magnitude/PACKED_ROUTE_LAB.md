# #289 packed-range and ordered expert-consumption prototype

**Classification: SYNTHETIC_PACKED_ROUTE_HOST_IO_ONLY.** This extends the
per-expert file laboratory with actual positional reads from a single synthetic
pack, more representative of an artifact holding multiple tensor extents than
one file per expert. This is not a GGUF parser, a native expert kernel, model
admission, device memory or a performance result. No runtime/shared library,
workflow, dependency, shipping API or v1.0.0 source has changed.

## Implementation and bounds

- Strict externally pinned UTF-8 JSON range manifest. Exactly one fixed-name
  regular synthetic pack, numeric sorted unique raw layer/expert keys,
  nonoverlapping in-bounds positive byte ranges, SHA-256 of each range.
  Physical range order need not follow expert ID order; padding is not read.
  Maximum pack 256 MiB, individual extent 64 MiB, manifest 16 MiB, extent count
  65,536. These are lab-specific safety bounds, not production limits.
- One read-only no-follow descriptor, opened relative to the already pinned
  directory, with identity/size/mtime/ctime and directory-entry checks before
  starting an extent, before publishing its payload, and when accessing
  resident contents. Missing, replaced, mutated, wrong-sized and
  nonregular files fail closed. The range digest must match before publication.
  This is not hostile filesystem attestation, full-pack scanning, or
  real-model provenance. Path components above the pinned directory and
  manifest provenance remain externally controlled.
- Actual Linux `os.preadv` reads into the one staged buffer at
  `range.offset + completed_bytes`; no seek races or whole-pack materialization.
  The scheduler's existing demand priority, reserve, capacity, cancellation and
  preemption semantics are reused through a storage seam. Incomplete reads and
  integrity failures reclaim pending payload reservations; the pack descriptor
  remains held until scheduler close. Preconditions reject unavailable
  positional-read support. Cooperative calls do not interrupt OS reads.
- The ordered top-k synthetic consumer hashes length-framed keys and actual
  demanded resident bytes, without exporting mutable payloads or resident
  views. All experts in the row must be present together; top-k that exceeds
  the resident cap is refused before transfers. No assumed native kernel
  serialization, arithmetic, zero-copy device access, memory fences, or
  compute-result quality.
- Route driver reuses the strict v1 trace parser, accepts only synthetic
  fixture origin, checks route fixture digest against the exact manifest
  digest and byte layout against every range. Bounded to 512 route rows and
  512 cooperative speculative steps per row. The prior-route policy selects
  only the previous **completed** row for that same raw layer; it uses a
  fixed idle-step allowance before the current route is consumed. No
  future-route oracle. Mispredictions never enter demand consumption.
  Each row explicitly releases residency; this isolates prefetch from
  persistent cache benefit. No concurrent worker or compute overlap.

```sh
python -B -m unittest discover -s research/magnitude -p 'test_*.py'
python -B research/magnitude/expert_replay.py --self-test
python -B research/magnitude/packed_route_lab.py
```

No model downloads, native libraries, network operations or user workstation
testing. Python 3.12.16, Linux x86_64. 60/60 discovered tests (19 new packed and
route tests, 41 existing), plus 11/11 original simulator checks. Eight separate
scratch-only injected negatives were rejected: manifest pin bypass, overlap
bypass, lost positional offset, digest gate bypass, identity gate bypass,
non-demand top-k acceptance, whole-top-k preflight bypass and future-route
oracle. No mutants retained.

## Recorded model-free experiment

Eight 64 KiB deterministic experts across two raw routed layers (IDs 0 and 3),
12 ordered top-2 route rows over six positions. Pack size: 524,370 bytes
including small header and padding. Resident plus reservation cap: 256 KiB,
demand reserve: 128 KiB in speculative mode, scratch/copy chunk: 16 KiB.
Prior-route prefetch can execute at most ten cooperative steps during each
row's available synthetic idle window. Demand-only and prior-route policies
run in both orders, with fresh scheduler and no claimed page-cache reset.

Each trial reproduced the exact independent synthetic consumer oracle
`7e306afd4a3e45ba240faff5fd1f30b0ddd52976748212b3d08f4fbaddc6d36d`.
Both trial orders produced identical non-time counters:

| Counter | Demand only | Prior-route prefetch |
|---|---:|---:|
| Ordered demanded payload bytes consumed | 1,572,864 | 1,572,864 |
| Actual OS positional read calls | 96 | 112 |
| Bytes read / copied | 1,572,864 | 1,835,008 |
| Ready-payload demand hits | 0 / 24 | 16 / 24 |
| Demand-ready cooperative steps | 120 | 40 |
| Additional idle-work steps | 0 | 100 |
| Total cooperative work steps | 120 | 140 |
| Partial transfer discarded bytes | 0 | 0 |
| Peak resident + reserved payload | 131,072 | 196,608 |
| Peak scratch payload | 16,384 | 16,384 |
| Final resident / reserved / scratch bytes | 0 / 0 / 0 | 0 / 0 / 0 |

In this intentionally mixed synthetic route, 16/24 ready hits and 66.7% fewer
demand-ready steps came with **16.7% more actual host reads/copy bytes and 20
more total work steps**. The idle steps are extra work, not proven free compute
overlap; no physical NVMe traffic or GPU/PCIe measurements were made. Zero
partial-transfer discarded bytes does not mean zero wasted speculation: four
fully transferred mispredicted 64 KiB payloads explain the 256 KiB excess
traffic. This is evidence for conditional experimentation, not adopting
unconditional speculative streaming. Scratch and resident bytearray payload
counters exclude Python memory, OS cache, native memory and metadata.

Recorded receipt: [packed-route-lab-results.json](packed-route-lab-results.json)
(SHA-256 `e63975879d94d7c9ae682b3771253e41a690f29c931c5a2b681e8818f753c712`).
Time counters are observational, not deterministic or decision-grade
performance samples. The actual file-data and route hashes are deterministic.

## Acceptance boundary

Native immutable tensor extent binding, complete model artifact identity,
native host/device budgets and allocator overhead, DMA lifetime/fences,
drain-before-unload, native quality/parity, native failure/cancellation and
end-to-end benchmark controls remain NOT_RUN. Do not integrate into the
release or close #289 on this receipt. Subsequent work must determine whether
the exact engine provides safe usable bounded range dispatch and demonstrate
benefit over static placement on representative matched routes. No capability
or native performance win is asserted.
