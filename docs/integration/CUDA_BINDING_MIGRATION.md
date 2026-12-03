# CUDA binding migration (#318)

Status: source port reviewed; native evidence pending on the RTX 5070 Ti
qualification host. Nothing here claims GPU support until that evidence exists.

## Dependency surface

`cudarc = 0.19.10` with `default-features = false` and exactly
`std`, `driver`, `dynamic-loading`, `cuda-12090`:

- The CUDA 12.9 driver API is selected explicitly, so a `cuda` build no longer
  runs `nvcc --version` at build time.
- No CUDA runtime, NVRTC, cuBLAS/cuBLASLt or cuRAND loaders are compiled in.
  The runtime does not compile or load caller-supplied PTX.
- Lock delta against the integration base: `cudarc 0.12.1 -> 0.19.10` and an
  added `libloading 0.9.1` (cudarc's loader); nothing else.

## Driver loading (fail closed)

`engine/cuda_driver.rs` runs once per process before any cudarc call, caches
its verdict in a `OnceLock`, and maps it to `CudaError::DriverNotFound` (no
driver) or `CudaError::UntrustedDriver` (refused). Later calls return the cached
error instead of reaching cudarc's loader, which panics when no library exists.

Windows (`engine/cuda_driver_windows.rs`): cudarc probes `cuda.dll`,
`cuda64.dll`, `cuda64_12.dll`, ... through the default DLL search order before
it tries `nvcuda.dll`. Pre-loading the real driver alone does not stop a
planted `cuda*.dll`, because that is a different module name. The probe
therefore:

1. refuses if any cudarc `cuda*` candidate resolves on the DLL search path
   (`SearchPathW`: locate only, nothing mapped or executed);
2. loads `nvcuda.dll` with `LOAD_LIBRARY_SEARCH_SYSTEM32` and keeps it loaded,
   so cudarc's later plain-name load binds to that module;
3. verifies the loaded file is `%SystemRoot%\System32\nvcuda.dll`.

Residual risks: a file planted between the search-path sample and cudarc's own
load, and a host-process `SetDllDirectory` change, are outside this check.
Linux keeps the platform loader's standard search, which the operator controls.
A driver older than the CUDA 12.9 API can still lack a symbol that cudarc
resolves lazily; the qualification host's driver must support CUDA 12.9.

## Device and memory API

- Device enumeration refuses zero, negative or inconsistent memory and
  compute-capability readings and never assumes all VRAM is free.
- `CudaMemoryBuffer` owns a zero-initialised `CudaSlice<u8>`; copies check
  exact sizes and synchronise the stream; cross-buffer copies lock both
  buffers in address order. `with_slice(|slice| ...)` replaces the old
  `as_ptr`, which returned a `MutexGuard` that callers could hold across
  other buffer calls.
- The public arbitrary-PTX `FlashAttention::load_kernel(&str)` (no callers) is
  removed.

## GPU allocator

`CudaGpuAllocator` (`engine/gpu_allocator_cuda.rs`, feature `cuda`) replaces
the former HashMap simulation. It owns a context and its own stream, records
real `CudaSlice<u8>` allocations in a ledger capped at
`total - max(256 MiB, total / 10)`, and takes the same process-wide admission
gate and predicate as GGUF offload (`engine/gpu_admission.rs`) before every
native allocation. `GpuManager` builds it for the CUDA backend and refuses
instead of falling back to the CPU. Native evidence:
`tests/cuda_allocator_native_test.rs` (`GG_CORE_NATIVE_CUDA=1`).

## GPU flash attention

GPU flash attention is delivered through llama.cpp: its
`GGML_OP_FLASH_ATTN_EXT` kernel is selected per GGUF load by
`GgufConfig::flash_attn` (`FlashAttentionPolicy::{Auto, Enabled, Disabled}`,
mapped to `llama_flash_attn_type` -1/1/0) and by `GG_CORE_FLASH_ATTN=auto|on|off`
for the daemon. `Enabled` is refused without GPU layer offload. The
working-memory estimate always keeps the non-flash score bound, so it stays
conservative under every policy. The former `CudaFlashAttn`, `MetalFlashAttn`
and `cuda::FlashAttention` types never executed a kernel and had no serving
caller; they are retired. Native evidence is pending:
`tests/gguf_cuda_flash_attn_test.rs` (`GG_CORE_NATIVE_CUDA=1`, pinned model).

## Metal

`MetalGpuAllocator` (`engine/metal_allocator.rs`, `metal` feature on macOS) is
now a native metal 0.28 allocator on the same ledger and admission gate. It is
written but not compiled or run (build-first mode, no Apple hardware), so it is
unqualified, and GG-CORE does not claim Metal GPU support. See
[V1_GPU_COMPLETION_BUILD_FIRST.md](V1_GPU_COMPLETION_BUILD_FIRST.md) for that
and the pre-weight admission, MoE placement, environment identity and CUDA
architecture changes.
