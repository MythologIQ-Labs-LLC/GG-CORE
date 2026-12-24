# ADR-008: Backend Capability Contract and BitNet-Compatible Backend Path

**Status:** Accepted by the owner on 2026-12-22. The acceptance replaces the BitNet-path and benchmark acceptance criteria of #48 and the adapter criteria of #51: Lane A (a ternary GGUF through the existing loader) is the only BitNet route, it is post-v1 and unqualified, and no separate BitNet adapter is built. Acceptance is a decision record; it qualifies nothing.
**Date:** 2026-12-22
**Issues:** [#48](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/48) (this ADR), [#51](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/51) (experimental adapter), [#49](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/49) (schema, closed), [#50](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/50) (hardware and selection policy, open)
**Baseline:** `int/d1-d8-convergence` at `302445ec`. Source was read; nothing was built or run for this record.

This record changes no code, no advertised capability, no default and no v1 support cell. BitNet stays experimental and outside the v1 support claim, as the owner directed on [#160](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160) on 2026-12-03.

---

## Context

Issue #48 asks for an architecture in which backends declare what they can serve and the runtime selects on those declarations, with BitNet as a specialized candidate that must not leak its assumptions into the runtime. Most of the contract now exists in code. What was missing is the decision record that states the contract, the rule against fallback, and what "BitNet support" means against the pinned native dependency.

Two different things are called BitNet, and they must not be merged:

- **Lane A, upstream ternary GGUF.** The llama.cpp revision GG-CORE pins contains a `bitnet` model architecture and the ternary tensor types `TQ1_0` and `TQ2_0`.
- **Lane B, Microsoft bitnet.cpp.** A separate project on its own llama.cpp fork, with its own `I2_S` and `TL1`/`TL2` kernels and model files.

A shared GGUF container is not a shared tensor encoding.

---

## Decision

### 1. The capability contract is the existing schema, and it is output-only

The contract is `RuntimeBackendCapabilities`, schema version 1, in `core-runtime/src/models/backend_capabilities.rs`, published through the authenticated `capabilities_request` snapshot (`models/capability_snapshot.rs`, `ipc/handler_capabilities.rs`). The detailed contract text stays in [V1_BACKEND_CAPABILITY_CONTRACT.md](../integration/V1_BACKEND_CAPABILITY_CONTRACT.md); this ADR is its decision record.

- A backend declares `model_formats`, `compiled_paths`, `supports_streaming`, `supports_kv_cache` and `qualified_paths` (`backend_capabilities.rs:62-77`).
- A serving path is one task on one execution target. No Cartesian product is inferred (`backend_capabilities.rs:39-49`).
- The types serialize but do not deserialize, so a client or a file cannot supply a support claim (`backend_capabilities.rs:42-44`, `58-60`).
- Four evidence levels stay separate: compiled code, source test, real model through authenticated IPC, release-qualified installed product. `compiled_paths` records only the first. `qualified_paths` is empty in every build (`backend_capabilities.rs:137`, `152`; `capability_snapshot.rs`, `qualified: Vec::new()`).

### 2. There is no automatic fallback between backends

A request or a load that cannot be served by the backend it names is refused with a typed reason. It is never retried on another backend, another execution target or a remote service. The "Remote Fallback, Optional" box in the #48 diagram is rejected: GG-CORE has no network inference path.

The code already behaves this way:

| Rule | Location |
| --- | --- |
| Unknown serving format must not downgrade to another backend | `models/backend_dispatch.rs:24-26`, `41-52` |
| A non-GGUF file with no manifest is refused, not passed to the GGUF loader | `models/backend_dispatch.rs:146-160` |
| Unsupported architecture is rejected before hashing or load | `models/backend_dispatch.rs:162-168` |
| One backend is chosen, then loaded; a load error is returned, with no second attempt | `models/backend_dispatch_load.rs:36-48` |
| A pinned backend is never substituted; more than one eligible backend selects none | `models/backend_eligibility.rs:58`, `66-90`; `models/backend_selection.rs:13-21` |
| GPU layers requested on a build or host without the GPU path are refused, not run on CPU | `engine/gguf/offload.rs:40-45`; `engine/gguf/offload_devices.rs:40`, `84` |

Degradations inside one backend exist and are not backend fallback. They are listed so they are not mistaken for it: the ONNX hash tokenizer used when no `tokenizer.json` is present (`engine/onnx/tokenizer.rs:36-47`), speculative decoding returning to target-only decoding on the same model (`engine/gguf/speculative_lease_adapters.rs:4`), and llama.cpp flash-attention `Auto` (`engine/gguf/working_memory.rs:13`).

### 3. How a new backend is admitted

1. It gets its own `BackendKind` variant (the enum is `#[non_exhaustive]`) and its own entry from `compiled_backend_capabilities()`, compiled only under its own Cargo feature. The default build and the v1 package do not enable it.
2. It lives in its own module behind the existing `Model` trait object returned by the dispatcher. It adds no backend-specific field to the scheduler, IPC, lifecycle or security pipeline.
3. It uses the existing custody, admission, cancellation, ingress and egress boundaries. It opens no listener and starts no unmanaged process.
4. It declares `compiled_paths` only for code that can actually serve. `qualified_paths` stays empty until a trusted evidence registry supplies exact cells.
5. It is never the default and is never selected automatically. Selection requires an explicit pin or exactly one qualified candidate.
6. A second llama.cpp or ggml build in the same process needs a symbol, ABI and lifetime review first.

### 4. BitNet is represented as two lanes, neither supported

**Lane A is not a new backend.** A ternary GGUF is a model architecture and tensor encoding inside the existing GGUF backend. It needs no adapter, no new `BackendKind` and no new dependency. It needs qualification like any other model family. Until one exact model is qualified, GG-CORE makes no BitNet claim.

**Lane B is a separate optional adapter and is deferred.** It is justified only if Lane A is measured first and Lane B then shows a benefit in accuracy, speed, memory or energy on equivalent weights that Lane A cannot give. The blockers recorded on #51 (forced server target, UI and OpenSSL defaults, download and code-generation steps in its setup script, a second llama.cpp fork) stand.

### 5. A disclosure gap to close before any Lane A claim

The contract discloses the container format (`"gguf"`), not the model architecture or tensor encoding. A manifest-free ternary GGUF would take the `GgufDefault` route (`backend_dispatch.rs:43`) and appear in the snapshot as ordinary GGUF text generation. That is not a fallback and not a support claim, because `qualified_paths` is empty, but it is not explicit disclosure either.

Before Lane A is qualified, the loaded-model entry should report `general.architecture` and the file type read from the loaded model, as optional output-only fields. This is a logic change (L2) touching the IPC snapshot and is gated by the [#112](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112) compatibility review. It is proposed here, not implemented.

---

## Evidence: what the pinned source shows

`core-runtime/Cargo.toml:41` and `core-runtime/Cargo.lock` pin `llama-cpp-2` and `llama-cpp-sys-2` 0.1.162 to `dialai-ca/llama-cpp-rs` revision `8057364c9055b371cd81a5a37d4b3c1cf5e7df7b`. In the local cargo checkout of that revision the `llama.cpp` submodule is at `1579b02545274244eb159d204218d8dfab37baf0`. This supersedes the pin (0.1.161, llama.cpp `d8123504`) examined on #48 and #51 on 2026-12-04.

**Verified by reading that checkout:**

| Finding | Location in `llama.cpp` |
| --- | --- |
| `GGML_TYPE_TQ1_0 = 34`, `GGML_TYPE_TQ2_0 = 35` | `ggml/include/ggml.h:253-254` |
| No `I2_S`, `TL1` or `TL2` tensor type in the enum (types end at `F8_E4M3 = 43`) | `ggml/include/ggml.h:245-263` |
| File types `MOSTLY_TQ1_0 = 36`, `MOSTLY_TQ2_0 = 37` | `include/llama.h:155-156` |
| Architecture `bitnet` is registered and constructed | `src/llama-arch.cpp:99`; `src/llama-model.cpp:240-241` |
| BitNet tensor layout and graph, with attention and feed-forward sub-norms | `src/models/bitnet.cpp` (152 lines) |
| Ternary quantize, dequantize and row validation | `ggml/src/ggml-quants.c:2332-2483`, `5706-5710` |
| CPU dot-product kernels are wired for both types | `ggml/src/ggml-cpu/ggml-cpu.c:411-418` |
| x86 kernels with AVX2 branches; ARM and RISC-V variants; generic versions | `ggml/src/ggml-cpu/arch/x86/quants.c:1458`, `1590`; `ggml/src/ggml-cpu/quants.c:529`, `581` |
| No `TQ1_0`/`TQ2_0` reference under `ggml/src/ggml-cuda` or `ggml-opencl` | search returned nothing |
| Ternary types are referenced by other GPU backends: Vulkan (`ggml-vulkan.cpp` and `vulkan-shaders/dequant_tq1_0.comp` among 11 and 10 files), Metal (`ggml-metal-common.cpp:100`, `126`; `ggml-metal-device.cpp:1261`; `TQ2_0` in 11 files, `TQ1_0` in 1) and SYCL (1 file each). Source references only; none was built or run. GG-CORE has a `gguf-metal` feature, so a ternary model is not CPU-only by construction on macOS | file counts from a search of `ggml/src/ggml-{vulkan,metal,sycl}` at the pinned revision |
| Converter and quantizer offer `tq1_0`/`tq2_0` | `convert_hf_to_gguf.py:60`, `230-231`; `tools/quantize/quantize.cpp:49-50` |
| The Rust build script turns the server, tools, examples, tests, app and curl off | `llama-cpp-sys-2/build.rs:533-548` |
| The GG-CORE load dispatcher applies no model-architecture or tensor-type allowlist to a GGUF file | `models/backend_dispatch.rs:41-52`; `models/backend_dispatch_load.rs:36-48` |

**Not verified:**

- That the pinned revision builds and that a ternary GGUF loads, decodes correctly, cancels and unloads through GG-CORE. Nothing was built or run.
- Which tensor types any published BitNet b1.58 model file actually contains. No model was downloaded. If a file uses `I2_S`, the pinned source has no type for it and Lane A cannot serve that file.
- Output quality of `TQ1_0`/`TQ2_0` conversion against the original weights, and any speed, memory or energy figure for either lane.
- That GG-CORE's working-memory estimate is correct for the `bitnet` architecture.
- Any CUDA behaviour for ternary tensors beyond the absence of source references.
- The current state of Microsoft bitnet.cpp. The #51 findings are for its revision `0b341e58` as recorded on 2026-11-29 and were not re-read.
- That the local cargo checkout is byte-identical to the upstream revision. The commit ids match; the tree was not re-hashed.

The background claims about BitNet b1.58 (weights restricted to -1, 0, +1, about 1.58 bits each, trained that way rather than quantized afterwards) come from the published papers and the Microsoft repository. They were not re-checked for this record. `quantize.cpp:49-50` labels `TQ1_0` as 1.69 and `TQ2_0` as 2.06 bits per weight.

---

## Alternatives considered

- **Build the #51 adapter first.** Rejected as the first step. It adds a second native stack and a new dependency before the path already compiled into GG-CORE has been tried.
- **Declare BitNet supported because the source contains it.** Rejected. Source presence is the lowest of the four evidence levels.
- **Add `BackendKind::BitNet` now as a placeholder.** Rejected. An enum variant with no serving code would advertise a backend that cannot serve. The test `onnx_generation_and_unsupported_bitnet_are_not_advertised` (`models/backend_capabilities_tests.rs:58-68`) guards against this.
- **Fall back to the GGUF backend when a specialized backend fails.** Rejected by decision 2.

---

## Consequences

- The capability contract and the no-fallback rule have a decision record. Code and contract document were already in place.
- #51's adapter stays unbuilt. Its acceptance criteria are not met and are not replaced by this ADR; replacing them needs the owner.
- The #48 acceptance line "BitNet is represented as an experimental backend path" is met only on paper by this record. It is not met in the running product until Lane A is qualified or a Lane B adapter exists.
- Hardware-influenced selection remains owned by #50.

## Smallest experiment that would settle Lane A

Not run. It needs a native build, an owner-approved licensed ternary model with a pinned digest, and a quiet host.

1. Record the model's `general.architecture` and per-tensor types with the pinned `gguf-py` reader. Stop and record "unsupported" if any tensor type is absent from `ggml.h`.
2. Load it through the existing GGUF loader and authenticated IPC, CPU only, with a bounded context and manifest digest.
3. Check one deterministic greedy generation against an independent reference run of the same file on the same llama.cpp revision.
4. Record peak working memory against the estimate, first-token and decode timing warm and cold, cancellation and release.
5. Only if 1 to 4 pass and a specific shortfall is measured, scope a Lane B comparison under decision 3.

## Revision history

| Date | Change |
| --- | --- |
| 2026-12-22 | Proposed. Supersedes the unmerged reassessment note of 2026-12-04 (commit `11da4b3d`) for the current pin. |
| 2026-12-22 | Accepted by the owner, replacing the BitNet-path and benchmark criteria of #48 and the adapter criteria of #51. Added the reviewer's correction that Vulkan, Metal and SYCL reference the ternary types. #48 closed as decided; #51 closed as not planned. Hardware-influenced selection stays with #50. |
