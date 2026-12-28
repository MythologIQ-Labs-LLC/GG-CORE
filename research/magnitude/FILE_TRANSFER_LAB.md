# Bounded file-backed expert transfer laboratory — #289

Research-only next step after the logical replay and native-trace import contract. This is a running Python file-transfer prototype, not native GGUF inference, static placement OD-19, a native trace consumer, a performance qualification, or a v1.0.0 change.

## Contract

- Trusted synthetic regular files in a temporary directory, keyed by bounded numeric layer/expert IDs. Inventory gives expected byte length and SHA-256. The scheduler pins the directory descriptor, uses non-following read-only relative opens, rejects non-regular files, validates size up front, and checks file/directory-entry identity and digest before publishing to the resident set. This is not hostile-filesystem/model custody qualification: intermediate directory components, inventory provenance, file-system integrity and caller trust are outside scope.
- One cooperative transfer worker. Demand queue has priority over speculative queue; FIFO within each. Same-key requests deduplicate and promote a pending/active prefetch without restarting it. An unrelated demand preempts active speculation at the next step; in-flight bytes are discarded and never published. Queue is bounded; demand can displace a queued speculation, but saturation with demand fails explicitly. Demand requests rejected for capacity or I/O errors are terminal; caller would have to submit again deliberately.
- Two disjoint payload budgets: resident capacity accounts for all complete payloads plus the full active-destination reservation; staging capacity independently bounds one reusable scratch chunk. Speculative admission leaves an explicit resident demand reserve. Demand can evict complete speculative residents, but never already-demanded residents; explicit release is required. These are bytearray payload counts, not allocated RSS/heap, process memory, OS cache, pinned host or GPU memory. Python metadata, allocator overhead, file-system cache and temporary execution state are outside the two payload counters.
- Every step reads at most one scratch chunk via unbuffered OS file read into the scratch buffer and copies it into the reserved destination. Destination becomes resident only after separate integrity verification. No asynchronous I/O, DMA, background threads, overlapping model compute, or native cancellation semantics. A cancellation is cooperative between steps, not an interruption of an in-progress OS read. A cancellation handle refers to the shared deduplicated transfer, not an independent per-waiter future; request handles are lab-owned, single-threaded API objects.
- Reclaim active reservation, scratch and descriptor on cancellation/preemption/failure; release completed residency explicitly; closing the lab releases remaining payloads and closes the directory descriptor. Resident digests can be inspected without returning mutable payloads. No automatic model/quality changes, speculative retry, external network, native dependencies, or authority over production storage/placement.

This is deliberately separate from `expert_replay.py`, `native_trace_replay.py` and `capacity_envelope.py`. Those contracts are unchanged.

## Reproduce in a model-free Linux Python 3.12 environment (standard library only)

```sh
python3 -B -m unittest discover -s research/magnitude -p 'test_*.py'
python3 -B research/magnitude/expert_replay.py --self-test
python3 -B research/magnitude/file_transfer_lab.py
```

The lab creates three 256 KiB deterministic files in a temporary directory, never reads a real model, runs the same two-demand route with and without speculation, reverses scenario order for a second trial, and verifies exact route-digest parity. Capacity: 768 KiB resident including destination reservation, 256 KiB demand reserve, 16 KiB scratch/copy chunk. The speculative scenario starts one deliberately wrong prefetch for one chunk, then serves the first demand and performs one useful prefetch before the second demand. This is a controlled scenario, not a route prediction algorithm.

## Recorded execution

Python 3.12.16, Linux x86_64; 41/41 discovered unit tests (19 new and 22 existing) and 11/11 original logical simulator checks. Five independent scratch-only mutation controls each caused the intended test to fail: reverse demand priority; disable active speculative preemption; remove demand reserve; discard digest gate; remove active cancellation cleanup. No mutations retained.

Both recorded trials produced identical byte/counter meanings:

| Counter | Demand only | Speculation |
|---|---:|---:|
| Verified demand-route payload bytes | 524,288 | 524,288 |
| OS read calls | 32 | 33 |
| Bytes read / copied | 524,288 | 540,672 |
| Bytes discarded | 0 | 16,384 |
| Useful demand cache hits | 0 | 1 |
| Preemptions | 0 | 1 |
| Failed / rejected transfers | 0 / 0 | 0 / 0 |
| Peak resident+reservation payload bytes | 524,288 | 524,288 |
| Peak scratch bytes | 16,384 | 16,384 |
| Final resident/reservation/scratch bytes | 0 / 0 / 0 | 0 / 0 / 0 |

Observed additional traffic was 3.125% in this scenario, and exact delivered digests matched. This demonstrates bounded OS file reads/copies and cooperative demand-first behavior, including the cost of incorrect speculation; it does **not** demonstrate a performance win. Actual OS read, copy/hash and whole-scenario nanoseconds are retained in [file-transfer-lab-results.json](file-transfer-lab-results.json) (SHA-256 `eaab72798c9e45bbe4a70e32085fcb30fd453e67fab39d6af170866599192d35`). Page cache was uncontrolled, two trials are insufficient for latency inference, and measurement timing is not byte-reproducible across executions. Read calls and byte counts are actual unbuffered Python/OS reads, not physical NVMe traffic, PCIe/H2D, VRAM residency, GPU fences or compute latency.

## Still not run / acceptance boundary

Native demand paging requires a separately approved exact-binding hook, fail-closed native admission/working-memory accounting, hash-bound model extents, real OS/device memory and staging budgets, device-lifetime fencing and drain, native error/OOM/device-loss tests, representative exact-route/quality comparisons and end-to-end measurement against existing static placement. No native model, weights, prompts, GPU, CI, release, v1 runtime or integration is exercised by this laboratory. Keep #289 open; do not infer rollout authority from model-free checks.
