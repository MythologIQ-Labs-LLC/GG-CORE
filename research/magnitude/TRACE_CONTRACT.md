# #289 real-route import boundary

**Research only.** The first synthetic replay report used the locked protected-main source. The separately inspected live v1 candidate `int/convergence-wave1@ca35e642c6c9e65dc80bffd3c3f1eaca5bed3835` already implements OD-19 static `GG_CORE_MOE_EXPERTS=gpu|cpu|cpu:N` in `offload_moe_policy.rs`, `offload_devices.rs` and `offload_moe_fit.rs` under the architecture-specific conditions of `docs/integration/V1_MOE_GPU_EXPERTS_PLAN.md`. Thus static placement is **not a new research implementation task**. Use the approved, natively qualified version when available as the baseline; don't duplicate the facility or change candidate admission. A point-in-time capacity hint is not a reservation. Dynamic residency, paging and guarded prefetch remain post-v1 research.

The new adapter imports a narrow, privacy-minimized route trace and drives all seven existing replay policies on the exact same ordered choices. It never runs a daemon or collector, allocates model/GPU buffers, changes a router decision, imports prompts or proves native provenance. No model weights needed. An origin claim remains unverified even when the caller supplies the trace digest. Keep native traces local to the authorized evidence environment unless separately approved; a trace can reveal workload characteristics despite lacking prompt text.

## JSON v1 input

Exactly these top-level fields, no others:

- `schema`: `ggcore-expert-route-v1`
- `origin_claim`: `synthetic_fixture` or `native_observation`
- `schedule`: `single_sequence_token_major_decode`. Do not reorder layer-major or multi-sequence native schedules just to meet this format; those need a distinct replay model.
- `source_commit`: 40 lowercase hex digits; `binary_sha256`, `model_sha256`, `fixture_sha256`: 64 lowercase hex digits each
- `extents`: sorted unique rows with exactly `layer`, `expert`, `storage_bytes`, `host_bytes`, `device_bytes`. The three sizes must agree for this accounting version. If the engine converts/repacks the expert between tiers, refuse rather than pretending sizes match. Include the routed expert size inventory for all represented layers, not shared/dense weights.
- `layout_sha256`: SHA-256 of the extents list using UTF-8 JSON, sorted object keys, compact separators (see `layout_digest`).
- `routes`: rows with exactly `position` (zero-based relative generated position), `layer` (raw layer ID), `experts` (ordered, unique routed IDs; no weights or content). Each position must include every declared routed layer exactly once, in ascending layer order; top-k width must be constant per layer across positions. Hybrid layer gaps preserve raw identity and map bijectively to replay ordinals. No prompt IDs, texts, logits or paths.

Bounded intake: 32 MiB serialized trace, 65,536 extent entries, 200,000 route rows, layers 0..511, choices 1..64. These limits are research harness choices, not GG-CORE API guarantees.

## Run

```
python -B -m unittest discover -s research/magnitude -p test_native_trace_replay.py
python -B research/magnitude/expert_replay.py --self-test
python -B research/magnitude/native_trace_replay.py --trace TRACE.json --trace-sha256 EXPECTED_SHA256 --gpu-bytes EXPERT_RESIDENCY_BUDGET --host-bytes EXPERT_RESIDENCY_BUDGET --stage-bytes EXPERT_STAGING_BUDGET --calibration-positions N --out NEW_RESULT.json
```

Specify actual bytes available for routed experts after separately charging shared weights, working context, native overhead and headroom; not total advertised VRAM/RAM. The adapter refuses identical/existing output, including the input itself; fresh result path required. Trace and layout pin checks establish byte consistency with the supplied pins, not provenance or custody. Source and artifact pins must be independently verified at collection. The result compares logical traffic and checks identical route hashes and choice counts, not physical transfer timing or end-to-end performance. Prefill schedules, unequal tier sizes, native collection instrumentation and device-calibrated service curves remain explicitly unsupported.

## Executed remotely

Python 3.12.16, Linux x86_64; 12/12 new adapter tests plus 11/11 original simulator tests. Five single negative mutations each rejected: skip trace pin, accept duplicate fields, permit unequal tier byte sizes, bypass ordering, and falsely claim native provenance. All fixtures synthetic. No native trace/model run, no v1 source or dependency change. SHA-256 adapter `1f4d229393052bb955e205bb0c07d53cdea924bd86f4f9d62957f3cf2e19d3ce`, tests `23f475e6236ab985e1154d087f4b0e6e5f97ac59aee7e410019db2697b0220bf`.

## Necessary whole-expert capacity boundary (research-only extension)

The logical replay can report traffic even for a route whose expert cannot
possibly fit the declared remaining host/device budget. The adapter now adds
`capacity_envelopes` and links each policy to either the demand-only or the
speculative-reserved envelope. The existing counters are unchanged; they are
not executable scheduling receipts. A hypothetical full expert passes SSD →
host → GPU without unequal representation sizes. Neither tier can borrow
capacity from the other. The speculative envelope subtracts its reservation
independently from both tiers before checking non-speculative demand.

For each tier, the receipt distinguishes the largest declared expert (including
unobserved inventory), the largest actually selected expert, the largest
per-layer full top-k set and violation counts. It covers every imported row,
including calibration. An observed individual extent over either total
budget disqualifies this whole-expert path under those budgets; if only the
unreserved capacity is exceeded, reserve release or different execution
would be required. A full top-k set that cannot fit may require serialization
or more capacity; the trace does not prove the native kernel can serialize.
Unseen inventory cannot be treated as fully covered. Even zero violations
mean only **no payload-bound violation observed**, not a model-fit PASS.

Live pinned allocations, copies in flight, alignment, actual reserved native
memory, partial experts, CPU fallback and compute schedule are still unknown.
No automatic policy selection or admission is authorized by this report. No
physical memory/SSD/GPU proof is asserted. Previous logical replay receipts
remain historical and are not upgraded by this extension.

Run `python -B -m unittest discover -s research/magnitude -p 'test_*.py'`.
Ten new synthetic tests include an end-to-end 4-byte-expert / 3-byte-device
budget counterexample: replay retains identical route hashes and logical
counts but reports `OBSERVED_WHOLE_EXPERT_EXCEEDS_TOTAL`. Seven single
mutations are rejected (ignored reserve, pooled tiers, hidden unobserved
inventory, ignored full top-k set, fabricated native fit, missing policy
envelope link, and bypassed observed whole-expert check). 22/22 adapter and
envelope tests plus 11/11 original simulator checks passed on Linux.
