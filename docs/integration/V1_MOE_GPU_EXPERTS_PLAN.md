# MoE experts on the GPU: plan

**Status:** rev 2. Rev 1: PASS WITH CONDITIONS from a separate reviewer. The conditions below are binding and override the design text where they differ. This was an agent review, not an independent organisational sign-off (AGENT_PRINCIPAL_NOT_ESTABLISHED).
**Risk:** L2. Changes which loads the GPU admission check can accept. No new IPC frame, authority or dependency.
**Base:** `int/convergence-wave1` at `ad2875da`.
**Scope authority:** owner decision 2026-12-23, "Yes, add it" (support for placing MoE experts on the GPU).

## Problem
`offload_moe.rs::context_for` computes the MoE working-memory bound only for `MoeExpertPlacement::Cpu`. With `gpu` the estimate stays `usize::MAX`, so every MoE model is refused whatever the free VRAM. And `cpu`/`gpu` is all or nothing: Qwen4-35B-A3B IQ3_XXS has 11,980 MiB of routed experts (178 to 330 MiB per main layer), which does not fit whole on a 16 GiB card shared with a desktop, although most of it would.

## Goal
1. `GG_CORE_MOE_EXPERTS=gpu` with GPU offload is judged on its projected bytes: admitted if it fits, refused if not.
2. `GG_CORE_MOE_EXPERTS=cpu:N` keeps the routed experts of blocks `0..N` in host memory and lets the rest follow their layer onto the GPU (the same rule as llama.cpp `--n-cpu-moe N`).
3. A MoE load refused for lack of VRAM names the smallest `N` that would have fitted at that reading.

## Non-goals
No automatic choice of `N`, no expert cache, no change to the device reserve, to the bound's formula, to CPU-only MoE loads (still refused) or to Metal (still refused). No performance claim.

## Design
1. **Policy** (`offload_moe_policy.rs`): new variant `CpuBlocks(u32)`, spelled `cpu:N`, `N` a plain decimal in `1..=999` without sign, space or leading zero. Validation is that of `Cpu` (gguf-cuda and `n_gpu_layers > 0`), plus the range for direct Rust callers. `N` at or above the block count behaves as `cpu`. `as_str` becomes a `Display`-style owned spelling. `expert_on_host(name)` is the single Rust rule used by both projections.
2. **Override** (`offload_devices.rs`): one CPU buffer-type override, `^blk\.(<range>)\.ffn_(up|down|gate|gate_up)_(ch|)exps`, where `<range>` is a compact digit-class expression for `0..N` (for 27: `[0-9]|1[0-9]|2[0-6]`). A long alternation is avoided because llama.cpp compiles the pattern with `std::regex` for every tensor. The native params hold a raw pointer, so the pattern is interned for the process life; at most 999 short strings can ever exist.
3. **Bound** (`offload_moe.rs`): the MoE estimate is also computed for `Gpu` when the shape offloads to the GPU and the build is gguf-cuda. The bound already counts all routed-expert activation rows and is charged in full to every device, wherever the weights are, so its formula does not depend on placement.
4. **Projection** (`offload_projection.rs`, `offload_layer_split.rs`): the two `== Cpu && is_expert_tensor` tests become `expert_on_host`. Experts outside `0..N`, including an MTP block past `n_layer`, are charged to the device. Staging stays the largest host-resident block. Several devices: MoE keeps the full conservative demand on each (`split_projection_eligible` is unchanged; only `llama` and `qwen2` qualify, and a MoE model of either architecture is excluded explicitly).
5. **Refusal hint** (new sidecar `offload_moe_fit.rs`, pure): on an admission refusal of a model with routed experts, evaluate the same projection for `N = 1..=n_layer` and append `GG_CORE_MOE_EXPERTS=cpu:N would fit at this reading` or `no expert split fits`. It never changes the configuration or retries.
6. The post-weight and per-slot context checks are unchanged and remain the second line.

## Behaviour change
`gpu` is the default, so a MoE model loaded with GPU layers and no expert setting is now admitted if its projection fits; before, it was always refused. Dense models are unaffected.

## Fail-closed rules
Missing, malformed, per-layer-array or unknown-hybrid metadata still refuses. An unbounded estimate still refuses. Invalid `cpu:N` fails the load. CPU-only builds and `n_gpu_layers = 0` refuse `cpu:N`.

## Tests
- Policy: spellings, strict refusals (`cpu:`, `cpu:0`, `cpu:01`, `cpu:+1`, `cpu:1000`, `cpu: 1`, `gpu:1`), validation.
- Pattern: for every `N` in `1..=999` and every block index `0..=1100`, the pattern matches exactly `index < N`; it agrees with `expert_on_host` for expert, shared-expert, router and dense names.
- Params carry exactly one override, also after `with_no_alloc`.
- Projection: `cpu:0`-equivalent (`gpu`), partial and full splits conserve total bytes; staging; a block past `n_layer`; combination with partial `n_gpu_layers`.
- Bound gate: dense unchanged; `Gpu` bounded only with offload and gguf-cuda.
- Hint: smallest fitting `N`; none fits; dense model gets no hint.
- Negative controls, each must fail a test: off-by-one in the range; projection ignoring the split; bound enabled without offload.
- Native, owner-approved batch: Qwen 4 with `gpu` (expected refusal with a hint), then with the hinted `N`: load, generation, measured VRAM not above the projection, VRAM returned after unload, speed against `cpu`.

## Files
New: `engine/gguf/offload_moe_fit.rs`, `engine/gguf/offload_moe_pattern.rs`, with tests. Changed: `offload_moe_policy.rs`, `offload_moe.rs`, `offload_devices.rs`, `offload_projection.rs`, `offload_layer_split.rs`, `offload_preflight.rs`, `config_gpu.rs`, `cli/config_cmd.rs` if it prints the setting, `tests/gguf_moe_cpu_experts_test.rs`, `scripts/qualification/qwen4_perf.py`, `docs/integration/V1_GPU_COMPLETION_BUILD_FIRST.md`, `docs/release/V1_MILESTONE_GATES.md` (OD-19). Files stay at or under 250 lines, functions at or under 40.

## Audit conditions
Where the text above says 999, the limit is 512.

1. **Architectures.** `gpu` and `cpu:N` are bounded only for the hybrid allowlist (`qwen4exp`), whose bound was derived for that architecture. All other MoE models stay refused with these placements. The generic bound used by `cpu` now also refuses metadata that names an indexer cache or routed value experts, which it never modelled.
2. **Hint.** It says "weights plus one context" and names `GG_CORE_MAX_CONCURRENT`: the pool check for more contexts runs after the weights load.
3. **MTP blocks.** `cpu:N` never reaches a block at or past `N`, so `cpu:n_layer` is not `cpu` for a file with an MTP block. The hint searches to the highest expert block and tries `cpu` last. `qwen4exp` does not load its MTP block, so charging it (432 MiB for Qwen 4) is conservative.
4. **Several GPUs.** llama.cpp can enable pipeline parallelism, with several copies of the scheduler inputs, only when no tensor override is set, so the bound does depend on placement there. Experts on the GPU are refused with more than one device.
5. **Names.** Only plain decimals count as a block index, as in the native pattern.
6. **No silent no-op.** `cpu:N` is refused for a MoE model when it moves nothing at the requested layer count.
7. **API.** `as_str` keeps its signature and returns the family (`gpu`, `cpu`); `Display` gives the full spelling. The range is `1..=512` (llama.cpp's layer limit).
8. **Known gap.** CUDA `mul_mat_id` scratch comes from a pool outside the compute buffer and is not in the bound; it relies on the device reserve. `cpu` already has this exposure through op offload. The native run must compare measured VRAM with the projection.
