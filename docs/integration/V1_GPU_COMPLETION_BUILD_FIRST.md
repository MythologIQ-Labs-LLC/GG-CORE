# GPU completion lane (build-first, unqualified)

Branch `build/gpu-complete` (base `claude/v1-gpu-int` 8f952f9). The code was
written in build-first mode. It has been formatted (`cargo fmt --check`), but
not compiled, tested or run on a GPU, because Application Control blocks
`cargo build`/`cargo test` on the authoring host. None of it is qualified until
a native run records evidence. The scope stays CPU GGUF plus one resident model.
GPU paths are development-only.

## 1. Pre-weight GPU admission (review note N2)

Before this change, weights were loaded under the shared GPU gate and checked
only afterwards. Now `offload::load_weights` runs `offload_preflight.rs` under
the same gate before any weight allocation:

1. A llama.cpp `no_alloc` load uses the same device binding, `n_gpu_layers`
   and MoE override. It returns the layer count and the context dimensions,
   but allocates no tensor data and uses no mmap.
2. `offload_gguf_dir.rs` reads the GGUF tensor directory in bounded pure Rust.
   Each tensor's extent is the distance to the next offset, which is an upper
   bound. Malformed, truncated, duplicate or unaligned input refuses.
3. `offload_projection.rs` applies llama.cpp's `load_tensors` rule:
   * `i_gpu_start = max(n_layer + 1 - n_gpu_layers, 0)`, so the output layer
     goes to the GPU first;
   * input embeddings stay on the CPU;
   * if the model has no `output.weight`, a tied copy of `token_embd` is
     counted on the device;
   * unknown names count against the device.

   It then adds the largest host-resident layer that llama.cpp op offload may
   stage in the GPU compute buffer, plus one context estimate.
4. The total must fit on each eligible device under the shared reserve
   predicate (`max(256 MiB, total / 10)`). Otherwise the load fails with
   `pre-weight GPU projection refused before allocation: ...`.

The post-weight context check remains as the second line of defence.

Limits:
* The projection is a conservative refusal gate. It does not prove that a load
  fits, and external processes can still change free VRAM.
* The staging term applies only to this preflight. The per-context checks
  (`admit_context`, `preflight_pool`) do not include it yet.
* `fit_params` is not used, because it mutates the global logger.

Tests:
* Model-free: `offload_gguf_dir_tests.rs`, `offload_projection_tests.rs`.
* Native, not yet run: `tests/gguf_cuda_preweight_test.rs`, gated by
  `GG_CORE_NATIVE_CUDA=1`. It covers the refusal message, flat VRAM across a
  refusal for full and 1-layer offload, and a fitting load that generates.

## 2. MoE expert placement: `GG_CORE_MOE_EXPERTS=gpu|cpu|cpu:N`

* `gpu` is the default and leaves llama.cpp's placement unchanged. A
  `qwen4exp` model is admitted if its projection fits one CUDA device; every
  other MoE architecture is still refused, because its bound is not validated
  for this placement. See [V1_MOE_GPU_EXPERTS_PLAN.md](V1_MOE_GPU_EXPERTS_PLAN.md).
* `cpu:N` (`N` in 1..=512) keeps the experts of blocks `0..N` in host memory
  and has the same architecture and one-device limits as `gpu`. A split that
  moves nothing is refused.
* A one-device refusal names the smallest `N` whose weights plus one context
  would fit at that reading. `GG_CORE_MAX_CONCURRENT` contexts are checked
  separately after the weights load.
* `cpu` adds one CPU buffer-type override with llama.cpp's full
  `LLM_FFN_EXPS_REGEX`, `\.ffn_(up|down|gate|gate_up)_(ch|)exps`. GG-CORE does
  not use llama-cpp-2's `add_cpu_moe_override`, because that pattern omits the
  fused `gate_up` tensor.
* `cpu` requires gguf-cuda and `n_gpu_layers > 0`, at both config parse and
  load validation. It opts into an unqualified MoE context bound
  (`offload_moe.rs`): the dense FFN rows plus
  `3*n_used*n_ff_exp + n_used*n_embd + n_expert + 3*n_shared*n_ff_shexp`.
* Admission: routed expert bytes stay inside the existing host-RAM model-size
  reservation (`model.size()` counts every weight), so that side remains a
  conservative superset. The VRAM projection excludes routed experts and adds
  the largest layer's experts as op-offload staging.
* Wiring: the GgufConfig field is `moe_experts`. Parsing is in the
  `config_gpu.rs` sidecar. Daemon wiring is in `integrator.patch`.

Tests:
* Model-free: parse/validate, the projection split, the MoE metadata bound,
  and that the params carry exactly the override (also after the move into
  `with_no_alloc`).
* Native, not yet run: `tests/gguf_moe_cpu_experts_test.rs`, gated by
  `GG_CORE_NATIVE_CUDA=1` and `GG_MOE_MODEL=<moe.gguf>`.

## 3. Native Metal allocator (unqualified)

`engine/metal_allocator.rs` (`metal` feature on macOS) provides:
* zero-filled `StorageModeShared` buffers;
* ledger cap `recommendedMaxWorkingSetSize - reserve`;
* under the shared gate, a fresh admission of
  `recommendedMaxWorkingSetSize - currentAllocatedSize`;
* buffers created through `newBufferWithLength:options:` with a nil check,
  because metal's `new_buffer` wraps nil in `NonNull`;
* refusal when no device is present.

Tests:
* Model-free: the shared ledger tests.
* Native macOS, not yet run: `tests/metal_allocator_native_test.rs`, gated by
  `GG_CORE_NATIVE_METAL=1`.

The existing `engine/metal.rs` passes `usize` where metal 0.28 expects `u64`
(`new_buffer`), so the `metal` feature probably does not compile today. Fixing
that file was outside this lane.

## 4. Environment identity GPU facts (schema 2)

Everything below is computed at boot, before the sandbox.

`accelerators.cuda_driver`:
* With the `cuda` feature, it comes from `cuDriverGetVersion` through the
  cached fail-closed probe (`cuda_driver::driver_version`). That call needs no
  `cuInit` and creates no context.
* Otherwise, it is read only if the driver is already loaded: a System32
  `nvcuda.dll` found with `GetModuleHandleW`, or `libcuda.so.1` found with
  `dlopen(RTLD_NOLOAD)`.
* If the driver is not loaded, the value is `not-loaded`.

`accelerators.native_modules`:
* Covers ggml, llama, onnxruntime, cudart, cublas, nvcuda and libcuda modules
  that are loaded at boot.
* Enumeration uses `K32EnumProcessModules` via raw-dylib (no new windows-sys
  feature) or `/proc/self/maps`.
* Each module is hashed with the bounded `sha256_exact`, capped at 2 GiB.
  Only file names and digests are recorded.
* macOS reports `unsupported`.
* Modules loaded after boot are not covered.

`build.cuda_architectures` records the CUDA architecture setting (section 5).

## 5. Release CUDA architectures

llama-cpp-sys-2 forwards `CMAKE_*` environment variables to CMake.
`build_cuda_archs.rs` handles the setting:
* It validates `CMAKE_CUDA_ARCHITECTURES` and records it as
  `GG_CORE_CUDA_ARCHITECTURES`. The value is `llama.cpp-default` when unset and
  `not-compiled` without gguf-cuda.
* With `GG_CORE_RELEASE_CUDA=1`, a gguf-cuda build refuses unless the value is
  exactly the pinned list
  `50-virtual;61-virtual;70-virtual;75-virtual;80-virtual;86-real;89-real;90-virtual;120a-real;121a-real`.
  This is llama.cpp's CUDA 12.9 default, including Blackwell `120a-real`,
  pinned so it no longer depends on the toolkit.

llama-cpp-sys-2 does not rerun when `CMAKE_*` changes, so release builds need
a clean `llama-cpp-sys-2` build. No `.github` file was changed: the release
environment must export both variables. `integrator.patch` adds the value to
`version --json` as `cuda_architectures`.

## Remaining gaps

* Compile, clippy and run every test listed above. Native CUDA, MoE and Metal
  runs are still needed.
* The MoE compute bound and the staging bound need peak-VRAM evidence.
* Multi-GPU still requires the full demand to fit on each device.
* The identity still lacks device inventory and post-boot modules.
