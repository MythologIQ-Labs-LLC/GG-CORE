# C consumer example

`typed_consumer.c` shows the typed inference FFI from plain C: create a
runtime, authenticate, load an ONNX embedder and classifier, call
`core_embed` and `core_classify`, and release every Rust-owned buffer with
its matching `core_free_*` function. It is a reference, not a test: nothing
in CI compiles it.

## 1. Build the library and header

```sh
cd core-runtime
cargo build --release --features "ffi onnx"
```

The `ffi` feature runs cbindgen (`build.rs`) with `cbindgen.toml`, which
writes `include/gg_core.h` as **C** (not C++): enumerators are prefixed with
their type (`CoreErrorCode_Ok`, `CoreHealthState_Healthy`,
`CoreFinishReason_Stop`), and every struct and enum has a typedef. The header
keeps `extern "C"` guards, so C++ can include it too. Regenerate the header
whenever the FFI changes; the copy in `include/` is only as current as the
last `ffi` build.

The library is `target/release/gg_core.dll` (+ `gg_core.dll.lib` import
library) on Windows, `libgg_core.so` on Linux and `libgg_core.dylib` on
macOS.

## 2. Compile the example

MSVC (Developer Command Prompt):

```bat
cl /std:c11 /W4 /I include examples\c\typed_consumer.c ^
   /link target\release\gg_core.dll.lib /OUT:typed_consumer.exe
```

clang (Windows, with the MSVC import library):

```sh
clang -std=c11 -Wall -Wextra -I include examples/c/typed_consumer.c \
      target/release/gg_core.dll.lib -o typed_consumer.exe
```

clang or gcc (Linux / macOS):

```sh
cc -std=c11 -Wall -Wextra -I include examples/c/typed_consumer.c \
   -L target/release -lgg_core -o typed_consumer
```

## 3. Run

```sh
export CORE_AUTH_TOKEN=...   # the shared runtime token; never hard-code it
./typed_consumer /srv/gg-core models/embedder.onnx embedder \
                 models/classifier.onnx classifier
```

Place `gg_core.dll` next to the executable on Windows, or set
`LD_LIBRARY_PATH` / `DYLD_LIBRARY_PATH` elsewhere. Model paths are relative
to the base path and must lie under `models/`; the ids are the ids the
runtime assigns at load (the file stem for the existing embedded `core_model_load` contract). Use distinct file stems for simultaneously loaded models, including ONNX models in different directories. For ONNX, align the manifest `model_id` with the file stem; preserve the sibling `tokenizer.json` and filename-specific manifest. The IPC load API separately supports an explicit model ID. Do not assume a manifest overrides the embedded registry ID.

## Ownership rules

- `CoreEmbeddingResult` and `CoreClassificationResult` are always
  initialized by `core_embed` / `core_classify` (empty on failure), so they
  are always safe to pass to their `core_free_*` function.
- `core_get_last_error()` returns a thread-local string owned by the
  library; do not free it.
- Text inference usage (`core_infer_with_usage`) fills a caller-allocated
  `CoreInferenceUsage`: `prompt_tokens` is meaningful only when
  `prompt_tokens_known` is true.
- The binaries this example links against are unsigned development builds;
  release binaries are signed separately.

Hosted Windows positive embedded C evidence: [run 47685344375](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47685344375), producer `bc0cebd3b714e42958bb61d71e8c281acc04de4e`, 21/21 external C checkpoints using distinct MiniLM and DistilBERT stems. This is a separate qualification probe, not execution of this example or full ABI/platform acceptance.
