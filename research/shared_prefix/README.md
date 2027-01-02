# #344: shared-prefix numerical and lease laboratory

**SYNTHETIC_SINGLE_HEAD_CPU_ARRAYS_ONLY.** Research-only, independent of
v1.0.0. Exact base GG-CORE convergence
`ca35e642c6c9e65dc80bffd3c3f1eaca5bed3835`. No core-runtime changes,
model download, GPU, native dependency, CI, or architecture adoption.
NumPy was already available in the scratch executor; not added to a project
manifest. The earlier privately retained concatenated-softmax experiment is
not represented as reproduced byte-for-byte.

## Implementation

`shared_attention.py` contains three real numerical paths: a float64
concatenated-context scalar-per-row oracle; a grouped float32 control that
shares prefix K/V and materializes a full softmax score matrix; and a tiled
float32 grouped variant. For each block, accumulate the row maximum m,
the scaled sum z, and the weighted value numerator a. Given a subsequent
block maximum mb and new maximum m'=max(m,mb), rescale both existing
accumulators by exp(m-m') and add the new block with exp(score-m').
Return a/z only after all shared-prefix and private-tail blocks.
All-masked rows contribute zero (including an initially empty state).
No separate prefix/tail normalizations. Supports variable tail lengths,
no-prefix/no-tail inputs, and nonmultiple tile boundaries. Empty full
contexts and nonfinite inputs/logits/output are refused. Finite padded
entries are required even when excluded from normalization.

The lease reference model retains one immutable owned K/V pair only while
one or more handles exist. Exact caller-supplied domain, model/tokenizer/
adapter/context-config digests and token IDs bind the identity. A content
digest refuses conflicting K/V for the same live identity. Cross-domain
or any other identity mismatch cannot share storage or execute in the same
group. A byte cap and lease-count cap are checked before copying/admission;
outputs do not expose cached views. Cancellation means **synchronous
handle invalidation only**; surviving handles still work, stale/foreign/
duplicate handles are refused, last release or close removes accounted
payload. This is single-process single-threaded research: caller identity
is not authenticated, no inter-client ACL or actual asynchronous cancellation,
device fences, physical memory reclaim or native KV deduplication is proven.
External input arrays, Python/runtime overhead, hashing and computation
temporaries are not included in the cache's owned-byte accounting.

## Verification

```sh
cd research/shared_prefix
OPENBLAS_NUM_THREADS=1 python -B -W error -m unittest -v
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python -B -W error benchmark.py > receipt.json
```

Python 3.12.16, NumPy 2.3.5, Linux x86_64, OpenBLAS 0.3.30 (observed one
BLAS thread, affinity CPU 0). **16/16 tests**, compilation, and 8 scratch-only
guard-removal mutations rejected: online rescale, private-tail mask, content
pin, caller alias, mixed-identity check, byte cap, last-release accounting,
and tile bound. Test cases include extreme logit shifts, masked padding,
variable tails, zero length prefix/tail, nonfinite and overbound inputs,
cross-sequence tail independence, same-byte domain separation, identity
changes, conflicting content, cancellation/last-release, capacity refusal,
foreign/stale/duplicate handles, and independent oracle comparisons. No
claim of independent security acceptance.

## Measured synthetic comparison

The benchmark fixes tile=256, seed 20270102 + case index, one head of width
128, one decode query per stream, 128 tail tokens. Six shapes and 24 paired
trials each, alternating control/candidate order, six warmups per case
(three per method). A real float64 oracle checks every timed result outside
the timed region. Both methods include identical finite input validation in
timing. The comparator already shares prefix K/V: this is **not** a comparison
only against intentionally duplicated state. Both timed approaches retain
the same explicit K/V bytes. Setup excluded, raw ns values and exploratory
paired bootstrap intervals retained. Repeated entire run with identical
input hashes and identical max output errors; timing may vary. This is not
a statistical independent-host replication or native inference throughput.

| Streams | Prefix tokens | Full median ms (first) | Blocked median ms (first) | Paired blocked/full (first / repeat) | Largest explicit score matrix full → tiled |
|---:|---:|---:|---:|---:|---:|
| 1 | 3072 | 0.2138 | 0.5643 | 2.303 / 2.158 | 12,800 → 1,024 B |
| 4 | 512 | 0.1317 | 0.1696 | 1.214 / 1.279 | 10,240 → 4,096 B |
| 8 | 3072 | 0.7074 | 0.8622 | 1.188 / 1.158 | 102,400 → 8,192 B |
| 16 | 3072 | 0.9701 | 1.1572 | 1.175 / 1.161 | 204,800 → 16,384 B |
| 8 | 0 | 0.1152 | 0.1241 | 1.049 / 1.079 | 4,096 → 4,096 B |
| 8 | 128 | 0.1404 | 0.1733 | 1.247 / 1.251 | 8,192 → 4,096 B |

All 288 paired trials (576 method output checks across two executions)
passed the predeclared tolerance (rtol=3e-4, atol=2e-6); the maximum absolute
blocked error across the 6 shapes was about 2.83e-7. Paired ratios are medians
of per-trial ratios, not ratios of the displayed medians. The first and
repeat benchmark raw JSON hashes are:

- `benchmark-receipt.json`: SHA-256
  `48e3efeefd61a4319321a62370c2dc61c55e857e6747d0c3cbfd727b2a990790`
- `benchmark-repeat.json`: SHA-256
  `f2e13758fcbd2d0deb35d6a800a3dba87888b4950109b9f14df79d9c2ad34bc8`

The largest explicit score matrix falls 92% at 16 streams / 3072 prefix,
but online accumulators and other buffers remain; this is an array shape
calculation plus a bounded tile test, **not a 92% resident-memory reduction**.
Both group paths already share 5,242,880 explicit K/V bytes at that shape
versus 52,428,800 bytes for a fictional fully duplicated K/V representation.
The tiled candidate does not improve K/V residency relative to the shared
full control. This is synthetic array sizing, not actual native KV allocator
or VRAM measurement.

## Disposition and next gate

**NO-GO for promoting this tiled NumPy CPU method as a speed improvement.**
Every condition had a slower paired median vs the already shared full
control in both repeats, including single-stream and zero-prefix controls.
It provides a bounded-score-memory numerical reference and lifecycle
falsifiers, not an optimized native kernel or production recommendation.
The separate native shared-KV hypothesis remains open. The existing native
GGUF path is single-sequence prepared contexts; the pinned llama.cpp bindings
expose multi-sequence context/batch and KV copy/removal. The smallest next
native experiment is two same-scope sequences with common prefix and divergent
tails, comparison against independent native contexts and warm sequential
reuse, matched logits, real allocator residency, cancellation of one live
sequence without affecting the survivor, and explicit refusal of cross-scope
reuse. Requires exact native build/model/host authority and evidence.
Do not alter or consume the active v1 qualification lane. Issue #344 remains
open; the proposed native decision thresholds are not owner-approved release
gates. Qortara native aggregate and independent acceptance are NOT_RUN.
