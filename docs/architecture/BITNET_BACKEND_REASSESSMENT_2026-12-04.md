# BitNet backend architecture reassessment

Status: proposed disposition for #48 and #51; source feasibility, not native acceptance. 2026-12-04.
Baseline: GG-CORE d0fbf6961f472ff4c2bb890552fc3c742fe8d872.

## Decision recommendation

Retain the goal of resource-efficient native low-bit inference. Revise the experiment order: qualify the existing GGUF execution path first, then compare a separate bitnet.cpp adapter only if its specialized path offers demonstrable incremental value. Do not yet close #51 or treat a new backend as mandatory. The original experimental adapter acceptance needs owner disposition if replaced. Preserve #196's equal GGUF/ONNX/Hologram comparison; this is a separate low-bit experiment.

## Exact source evidence

Cargo.lock pins llama-cpp-2 and llama-cpp-sys-2 to 0.1.161 (registry SHA-256 7e5249e590eab4a5015ba35cf078a4548b941e841ef8024310c3a10b2edb7179 and e9bea77fde41bbc15a278891cd5edd2ba07c5260d162614b41080ba1f100b39b respectively). The upstream [0.1.161 tag](https://github.com/utilityai/llama-cpp-rs/tree/e7af607ebd5ec2932709ef918c17cca2f9b0fce4) references llama.cpp gitlink d81235049384534c167caea52b85a694f6103d14. At that exact gitlink:

- [ggml.h](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/ggml/include/ggml.h) declares TQ1_0 and TQ2_0 (34 and 35), no I2_S declaration found.
- [llama-arch.cpp](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/src/llama-arch.cpp) maps BITNET to bitnet; [llama-model.cpp](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/src/llama-model.cpp) instantiates llama_model_bitnet.
- [bitnet.cpp](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/src/models/bitnet.cpp) defines model tensor loading and graph construction; [CPU quants.c](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/ggml/src/ggml-cpu/quants.c) contains ternary dot-product kernels.
- [converter](https://github.com/ggml-org/llama.cpp/blob/d81235049384534c167caea52b85a694f6103d14/convert_hf_to_gguf.py) exposes TQ1_0/TQ2_0 choices, which does not prove every checkpoint is convertible.

The registry tarball bytes have not been independently acquired and compared with the tag/gitlink. These findings establish upstream source presence only, not a successful GG-CORE build, GGUF model compatibility, memory safety, performance, quality, or release support. Upstream [PR 8151](https://github.com/ggml-org/llama.cpp/pull/8151) merged ternary packing in September 2024. Microsoft's [BitNet](https://github.com/microsoft/BitNet) retains distinct I2_S/TL paths and advertises embedding models separately. A shared GGUF container is not a shared tensor encoding or task capability. The earlier #51 pinned-source server/UI/download findings remain relevant; do not assume their remediation or execute default setup.

## Smallest executable experiment

1. On an approved isolated development host, verify crate archives against Cargo.lock, inspect actual vendored source/build flags, and pin one licensed ternary generation checkpoint and its converted artifacts, tokenizer/template, conversion executable and fixture/rubric. Keep approved acquisition outside the offline runtime. No downloads or dependency changes authorized by this note.
2. Use the already implemented GGUF native loader and canonical secured IPC, CPU-only, bounded context, exact model digest. Establish actual architecture/encoding, deterministic correctness against an independent reference, finite working-memory estimate and measured peak, first sanitized output and warm/cold timings, cancellation and release. Existing working-memory acceptance and standalone gates remain applicable; if any fails, record the blocker rather than fabricate a supported cell.
3. If justified, build the separately pinned Microsoft comparator under enforced offline containment, with server/UI/network/default setup paths removed and link inventory audited. Compare semantically equivalent weights and task conditions; if formats/quality differ, report separate lanes. Distinguish raw kernel/backend from secured runtime costs. Do not compare embedding throughput to generation token rate.
4. Recommend reuse, distinct optional adapter, further research, or no adoption using actual measured quality, latency, memory, security parity and maintenance costs. Require owner disposition on replacing the original adapter requirement and on any new dependency or authority. A separate adapter must use existing lifecycle/admission/security boundaries and qualify native cancellation/reclamation. No dual llama/ggml linking without ABI/symbol and lifecycle assessment.

## Explicit limits

No production code, backend enum, advertised capability, default, or existing v1.0 requirement is changed by this reassessment. No new model or dependency acquired. No benchmark run, performance result, native proof, acceptance or closure. The v1.1 heterogeneous-placement scope lock remains in effect.
