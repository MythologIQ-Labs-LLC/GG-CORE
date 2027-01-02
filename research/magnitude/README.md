# #289: isolated Magnitude-inspired expert-residency experiment

**Classification: SYNTHETIC_ROUTE_ACCOUNTING_ONLY. Not native inference, GPU qualification, a release dependency, or an integration authorization.** No code under core-runtime, manifests, lockfiles, workflow files, or shipping interfaces was changed. Branch base: GG-CORE `73409379060249a458d9a674aa3d39ff42f7f78e`. Magnitude source review pin: `69df72bb8cf7ca2e156674b4f3640b3a98f0c182`. The experiment is original Python standard-library-only work, not a port of Magnitude code.

## Reproduce

```
python -B research/magnitude/expert_replay.py --self-test
python -B research/magnitude/expert_replay.py --out replay.json
```

Compare SHA-256 against `synthetic-results.json` (on PowerShell: `Get-FileHash replay.json -Algorithm SHA256`; on Linux: `sha256sum replay.json`). Python 3.12.16 Linux x86_64 executed 11/11 tests and 252 policy/capacity/seed/workload cases; a second full run produced byte-identical JSON. 3,870,720 route choices traversed across repeated cases, not unique model decisions. Ten distinct synthetic route digests (cyclic control generation is seed-independent). All seven strategies receive exactly the same evaluation routes within each budget/workload/seed group.

Source SHA-256: `660d98cc0d0c8d923415bb863317214edc3485c6cb123093755da41a458fc26b`.
Results SHA-256: `380fb0ce6e4620006c54842908a637587760c127a83407d66e236bbbf00fc4ff`.

The simulator uses 16 layers, 32 experts per layer, top-4 routes, fixed fictional expert sizes 1–4 MiB, 256 generated token positions, and 16 calibration positions. Budgets are 96/96, 96/288 and 192/576 MiB for GPU/host expert weights, not workstation capacities. Held-out evaluation uses recurring locality, phase shifts, uniform random and cyclic no-locality. Static calibration uses only the prefix; LRU and periodically aged LFU use live demand. Prefetch uses only the preceding token's same-layer route, not the future route; the guarded variant requires >=75% byte-weighted overlap across the preceding eight same-layer observations. This is an experimental threshold, not an empirically validated production parameter. Staging reserves 8 MiB independently on both host and GPU for speculative configurations, shrinking their demand cache accordingly. Data counted across both tiers can be duplicated and is charged separately. I/O and transfers are logical size counters, not physical SSD/GPU performance; compute, KV, operating-system overhead and queue/transfer timing are absent. Prefetch assumes completion before demand and is an optimistic upper-bound on how much demand traffic could be shifted earlier, not latency savings. The fixture test performs real tiny local read-only offset/length/hash verification and rejects corruption/truncation, not model custody qualification. No CUDA device or weights were available in this executor.

## Selected findings (relative to demand-only LRU, summed bytes across three seeds)

| Expert budget GPU/host | Workload | Policy | Total SSD | Total H2D | On-demand SSD | On-demand H2D |
|---|---|---|---:|---:|---:|---:|
| 96/96 MiB | Local | Static | -30.6% | -28.4% | -30.6% | -28.4% |
| 96/96 MiB | Local | Unguarded SSD prefetch | +13.7% | +13.7% | -58.3% | -58.3% |
| 96/96 MiB | Local | Guarded SSD prefetch | +10.1% | +10.1% | -43.4% | -43.4% |
| 96/96 MiB | Shifting | Guarded SSD prefetch | +9.7% | +9.7% | -33.6% | -33.6% |
| 96/96 MiB | Uniform | Unguarded SSD prefetch | +62.4% | +62.4% | -8.9% | -8.9% |
| 96/96 MiB | Uniform | Guarded SSD prefetch | 0% | 0% | 0% | 0% |
| 96/96 MiB | Cyclic | Unguarded SSD prefetch | +70.0% | +70.0% | 0% | 0% |
| 96/96 MiB | Cyclic | Guarded SSD prefetch | 0% | 0% | 0% | 0% |
| 96/288 MiB | Local | Static | -64.2% | -28.4% | -64.2% | -28.4% |
| 96/288 MiB | Shifting | Aged LFU | +373.2% | 0% | +373.2% | 0% |
| 192/576 MiB | Shifting | Static | -14.6% | +303.1% | -14.6% | +303.1% |

Static placement may beat dynamic LRU under a tight GPU budget and repeated scans, yet lose badly in transfer cost under a larger budget and changing routes. Aged LFU as implemented here is rejected as a default (not a judgment about all frequency policies). Guarded lookahead avoids useless speculation for the tight-budget uniform/cyclic controls, but it still pays reservation overhead at other budgets. No unconditional prefetch: the output validates logical demand-shifting conditional on locality, while total bytes may rise. Never infer throughput or latency from these counters. The full matrix is retained so unfavorable cases cannot be hidden.

## Native integration decision, staged

1. **First candidate: static MoE tensor placement, not dynamic paging.** On pinned main, `core-runtime/Cargo.toml` declares llama-cpp-2 0.1.158 compatible range; `core-runtime/Cargo.lock` resolves both bindings to **0.1.161** (safe wrapper crate SHA-256 7e5249e590eab4a5015ba35cf078a4548b941e841ef8024310c3a10b2edb7179; sys crate e9bea77fde41bbc15a278891cd5edd2ba07c5260d162614b41080ba1f100b39b). `core-runtime/src/engine/gguf/backend.rs` passes only `n_gpu_layers` to model params. [Exact 0.1.161 documentation](https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/model/params/struct.LlamaModelParams.html) lists `add_cpu_moe_override(Pin<&mut Self>)` and `add_cpu_buft_override(Pin<&mut Self>, &CStr)`. These are static CPU buffer-placement primitives, not per-expert SSD-to-GPU streaming. The native `fit_params` path changes global logger state and isn't thread safe; no automatic use. Revalidate against the actual shipped/post-v1 binding before implementation. No FFI change in this branch.
2. **Blocker:** `core-runtime/src/engine/gguf/working_memory.rs` explicitly classifies MoE/hybrid metadata as unsupported and estimates fail closed. Native architecture-specific accounting must be established before enabling a new placement path; do not bypass the model admission policy. Existing library-only MoE grouping/executor is not the native GGUF route or device scheduler. Existing v1.1 proposal owns the plan/admission/lifecycle design.
3. **Native trace proof:** using an explicitly approved isolated build and exact model/weight hashes, capture only numeric layer/expert IDs, byte sizes and phase on representative Qwen4 workloads and controls. No prompts/user data or raw tensor contents in receipts; route traces may encode workload characteristics so retain locally under owner custody. Compare fixed CPU expert placement, native GPU/static hybrid and demand paging if supported, using same weights/sampling/context. Record actual free RAM/VRAM, NVMe read latency and PCIe transfers, TTFT, decode, p50/p95 useful-answer time and quality. Trace replay must reproduce every actual routed choice. Narrow native hook discovery remains required; no callback or dynamic per-expert slice API is asserted available at 0.1.161.
4. **Only after real evidence:** propose a narrowly scoped allocation/transfer mechanism with immutable hash-bound artifacts, exact offset bounds, bounded RAM/VRAM/staging, prioritization, cancellation, I/O failure/OOM/device loss, completion fences and drain-before-unload; never alter chosen experts, introduce competing scheduler or automatically lower quality. Prefer static placement if faster or sufficient; compare demand-only before any speculative prefetch. Adopt guarded prefetch only with demonstrated end-to-end benefit and independently reviewed exact-artifact receipts.

Native benefit remains NOT RUN. No models downloaded, native libraries installed, runtime files altered, external services invoked by harness, or release triggered.

## Bounded file-transfer laboratory

See [FILE_TRANSFER_LAB.md](FILE_TRANSFER_LAB.md) for the research-only actual file I/O prototype, resource/verification boundaries and recorded synthetic measurements. No production integration or native performance claim.

## Packed-range route laboratory

See [PACKED_ROUTE_LAB.md](PACKED_ROUTE_LAB.md) for actual single-artifact
offset reads, ordered all-expert consumption, and matched no-lookahead
prefetch controls. This extends only the synthetic host-side laboratory.

## Adaptive speculation laboratory

See [ADAPTIVE_SPECULATION_LAB.md](ADAPTIVE_SPECULATION_LAB.md) for the
two-observation prefetch gate, bounded waste escrow, actual packed-range read
controls, and unfavorable challenge-route results. This is a conservative
synthetic host-I/O policy experiment, not a qualified performance win.

### Demand retention follow-up

[RETAINED_ROUTE_LAB.md](RETAINED_ROUTE_LAB.md) records an executable
demand-only, byte-bounded LRU retention experiment on the existing pinned
packed-range path. This is synthetic host file-I/O research, not a native
performance or production cache claim.
