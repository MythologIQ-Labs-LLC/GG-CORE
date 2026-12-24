<p align="center">
  <img src="docs/assets/gg-core-banner.webp" alt="GG-CORE: Standalone Local Inference Runtime" width="600">
</p>

<h1 align="center">GG-CORE</h1>

<p align="center">
  <strong>Greatest Good - Contained Offline Restricted Execution</strong><br>
  A local inference runtime that runs models for an application without giving the model network, data, tool or system authority.
</p>

<p align="center">
  <a href="https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/workflows/rust.yml"><img src="https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/workflows/rust.yml/badge.svg" alt="Rust CI"></a>
  <a href="https://github.com/MythologIQ-Labs-LLC/GG-CORE/releases/tag/v0.10.0-rc.1"><img src="https://img.shields.io/badge/pre--release-0.10.0--rc.1-orange.svg" alt="GG-CORE 0.10.0-rc.1 pre-release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="Apache 2.0 license"></a>
  <img src="https://img.shields.io/badge/status-pre--production-yellow.svg" alt="Pre-production status">
</p>

---

## What GG-CORE is

GG-CORE is a Rust inference runtime that wraps llama.cpp (through `llama-cpp-2`) for GGUF models and Candle for ONNX models. It runs on the host as a local daemon reached over authenticated IPC, or in-process through Rust, C FFI or Python bindings.

| Principle | What the code does today |
| --- | --- |
| **Contained** | The daemon applies a platform-specific process limit at startup. What that limit covers differs by platform; see [Platforms and containment](#platforms-and-containment). In-process embedding has no separate process boundary and runs with the host's privileges. |
| **Offline** | No HTTP, REST, WebSocket or TCP inference endpoint, and no model download path. Models are local files. |
| **Restricted** | Inference, cancellation and model load/unload require an authenticated IPC session. The daemon refuses to start without `CORE_AUTH_TOKEN`. |
| **Execution** | Model compute only. Every inference passes a prompt-injection scan before execution and PII sanitization before output leaves the runtime. |

### What GG-CORE is not

- Not a UI, desktop application or chat client.
- Not a plugin, and not a router to external or cloud inference providers. The consuming application owns its UI, model choice, provider routing and process supervision.
- Not an agent framework. It holds no tool, business-logic, data or system-action authority.
- Not an OS-wide sandbox. Network and filesystem isolation outside Linux seccomp depend on the host (see below).
- Not independently audited, and not FIPS 140-3 certified.

## Release status

| Item | State |
| --- | --- |
| Latest release | [`v0.10.0-rc.1`](https://github.com/MythologIQ-Labs-LLC/GG-CORE/releases/tag/v0.10.0-rc.1), a GitHub **pre-release** published 2026-11-05. There has never been a 1.x release. |
| Qualified scope | Local **CPU GGUF** inference, **one resident model**, authenticated IPC, on Linux x86_64, Windows x86_64 and macOS arm64 ([release gate #130](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/130)). |
| Not qualified | GPU (CUDA, Metal, multi-GPU), model hot-swap or automatic model switching, performance or speed claims, ONNX as a packaged release surface, and a stable embedded Rust/FFI API ([#112](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112)). |
| `main` | Carries post-RC work toward v1.0.0 that is not part of the qualified candidate. Pin an exact tag or SHA; do not float `main`. |

The [release support guide](docs/RELEASE_SUPPORT_AND_MAINTENANCE.md) has the pinning, smoke-test, troubleshooting and rollback procedure.

## Platforms and containment

From [SECURITY.md](SECURITY.md). `GG_CORE_SANDBOX` selects the mode; a requested sandbox that cannot be applied aborts startup.

| Platform | IPC transport | Daemon containment |
| --- | --- | --- |
| Linux x86_64 | Unix socket, created `0600` | **seccomp syscall allowlist** by default (denies `execve`, `fork`, `connect`; unknown syscalls kill the process). `GG_CORE_SANDBOX=enforce` adds cgroup v2 memory limits and needs privileges. |
| Windows x86_64 | Named pipe; remote clients rejected; pipe-name squatting fails startup | **Job Object**: memory cap, single process (no child processes), kill on handle close. It is **not** a syscall filter and does **not** isolate network, filesystem or principal. |
| macOS arm64 | Unix socket, created `0600` | **No daemon sandbox.** Sandbox is `off` with a loud notice. |
| In-process (Rust, FFI, Python) | None | None of its own. The host process's privileges and OS policy apply. |

On every platform, the model loader confines loads to `models/` and `tokenizers/` under the configured base path, resolves links against the real allowed root, opens files without following a final symlink, and verifies a sibling `manifest.json` hash when one exists. This is path confinement in the loader, not an OS filesystem sandbox. Network denial on Windows and macOS must come from the host (firewall, container, VM or OS policy).

## Build

The crate lives in `core-runtime/`. The declared minimum Rust version is 1.97.

```bash
git clone https://github.com/MythologIQ-Labs-LLC/GG-CORE.git
cd GG-CORE/core-runtime
cargo build --release --features gguf
```

| Feature | What it adds | Notes |
| --- | --- | --- |
| *(none)* | Control plane, security, registry, scheduler, IPC | Cannot execute a model. |
| `gguf` | llama.cpp text generation | Needs a C/C++ toolchain, CMake and libclang. The qualified RC surface. |
| `onnx` | Candle ONNX embedding and classification | Needs `protoc` at build time. Not a qualified release surface ([#171](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/171)). |
| `full` | `gguf` + `onnx` | Does not include language or hardware features. |
| `ffi` | C ABI (`cdylib`) and `core-runtime/include/gg_core.h` | Combine with a backend, e.g. `ffi,gguf`. |
| `python` | PyO3 module `gg_core` | No published wheel. |
| `advanced` | Experimental adaptive speculative decoding | Off at runtime by default; no demonstrated speedup. |
| `cuda`, `gpu`, `metal` | GPU backends | Experimental and not qualified. `metal` is macOS only. |
| `gguf-cuda` | llama.cpp CUDA kernels for GGUF (candidate) | Needs a supported CUDA toolkit, driver and GPU. Offload is opt-in and not packaged or installed qualified. |
| `gguf-metal` | llama.cpp Metal for GGUF on macOS (candidate) | The vendored llama.cpp enables Metal on Apple builds by default; this flag mainly gates GG-CORE offload admission. Not qualified. |

Native GGUF GPU builds additionally require an **explicit** `GG_CORE_N_GPU_LAYERS` setting (decimal number greater than zero, at most 2147483647) for the daemon to request offload. The default is zero, preserving CPU-only inference and prior security/resource behavior. A CPU-only build refuses a nonzero value rather than silently falling back. The same nonzero-offload refusal is enforced at model load for Rust and FFI callers, including CUDA-feature builds when llama.cpp reports no usable offload device, before opening the model file. A positive device probe permits a load attempt but does not prove actual GPU execution. The existing `cuda` and `metal` feature flags control GG-CORE's device-management modules and **do not** by themselves enable llama.cpp accelerated inference. The number of layers requested is not proof that any kernels ran on a GPU; confirm this with real installed output, VRAM and timing receipts before advertising acceleration. Example on an approved Windows CUDA test host: `$env:GG_CORE_N_GPU_LAYERS = "32"`, then run a locally built `--features gguf-cuda` daemon. Do not raise global memory ceilings or disable sandbox protections to make an offload test pass.

A native GPU-enabled build advertises only its **compiled GGUF text-generation CUDA/Metal paths** in the capability snapshot. This is not an assertion that the host has a working GPU or that the loaded model used it: hardware detection remains separate, and all `qualified_paths` remain empty without native installed evidence. The staged v1 source restores the main-scoped locked CUDA/Metal feature-graph metadata job. The isolated Linux qualification at `01e2770` resolved those graphs; this proves dependency resolution only, **not** native kernel compilation, execution or GPU correctness. See [the GPU gate reconciliation](docs/integration/V1_GPU_GATE_RECONCILIATION.md).

CI (`.github/workflows/rust.yml`) runs fmt, clippy and tests on Linux, macOS and Windows, plus clippy and tests for the `gguf`, `onnx`, `ffi`, `python` and `advanced` features, `cargo-deny`, and a model-free benchmark regression gate.

On Windows, set `LIBCLANG_PATH` to your LLVM `bin` directory and `CMAKE_GENERATOR` to your Visual Studio generator before a `gguf` build. Exact paths depend on the host.

## Run the daemon

The binary is `gg-core-cli` (`gg-core-cli.exe` on Windows). With no command it runs `serve`.

```bash
export CORE_AUTH_TOKEN='replace-with-a-long-random-local-secret'
# Unix only: the socket's parent directory must be owned by the daemon user,
# with no group/other write. A socket directly in /tmp is refused.
export GG_CORE_SOCKET_PATH="$HOME/.local/run/gg-core/GG-CORE.sock"
mkdir -p "$(dirname "$GG_CORE_SOCKET_PATH")" && chmod 700 "$(dirname "$GG_CORE_SOCKET_PATH")"

./target/release/gg-core-cli serve --model models/qwen2.5-0.5b-instruct-q4_k_m.gguf --model-id local-model
```

On Windows, set `$env:CORE_AUTH_TOKEN` in PowerShell; the default pipe is `\\.\pipe\GG-CORE`.

`serve` runs cryptographic power-on self-tests, preloads the model (a preload failure aborts startup), applies the sandbox, then opens the IPC server. The model path is relative to the base path and must be under `models/`. GG-CORE never downloads it. Ctrl+C stops the daemon gracefully; on Windows it also listens for Ctrl+Break.

From a second shell with the same token and socket path:

```bash
gg-core-cli live                 # process responds
gg-core-cli ready                # not ready until a model is loaded
gg-core-cli status --json
gg-core-cli models list --json
gg-core-cli infer --model local-model --prompt "Say hello." --max-tokens 32 [--stream]
```

### CLI commands

| Command | Purpose |
| --- | --- |
| `serve [--model PATH --model-id ID]...` | Run the IPC server (default). `GG_CORE_PRELOAD_MODELS` is the env equivalent. |
| `infer --model ID --prompt TEXT [--stream]` | Authenticated inference. `--model` is the model **ID**, not the file name. |
| `embed`, `classify` | Typed ONNX inference over IPC (needs a build with `onnx`). |
| `health`, `live`, `ready`, `status` | Probes and diagnostics. These are deliberately unauthenticated. |
| `verify` | Check config, authenticated IPC and the daemon's security posture. |
| `models list \| load <path> [--id ID] \| unload <id> [--wait-ms N]` | Model lifecycle. `load` and `unload` are authenticated. |
| `config show \| validate \| defaults` | Effective configuration. |
| `version [--json]` | Version, commit, build date and compiled features. |
| `prepare-k8s-socket-dir` | Linux Helm init-container helper only. |

### Key settings

| Variable | Default | Purpose |
| --- | ---: | --- |
| `CORE_AUTH_TOKEN` | unset (startup refused) | IPC authentication secret, 16+ bytes recommended. `GG_CORE_ALLOW_INSECURE_NO_AUTH=1` is a logged, development-only override. |
| `GG_CORE_SOCKET_PATH` | `/var/run/gg-core/GG-CORE.sock` or `\\.\pipe\GG-CORE` | IPC endpoint. |
| `GG_CORE_SANDBOX` | `seccomp` (Linux x86_64), `enforce` (Windows), `off` elsewhere | Daemon containment mode. |
| `GG_CORE_N_CTX` | `2048` | Native GGUF context window. |
| `GG_CORE_MAX_CONTEXT`, `GG_CORE_MAX_CONTEXT_TOKENS` | `4096` | Admission limits. They do not enlarge `GG_CORE_N_CTX`; set all three together for long prompts. |
| `GG_CORE_MAX_TOTAL_MEMORY` | max(2 GiB, 50% RAM) | Exact ceiling for resident weights plus working memory; also the Windows Job Object cap. |
| `GG_CORE_MAX_MEMORY_PER_CALL` | unset | Optional per-request ceiling, at most the total. |
| `GG_CORE_MAX_CONCURRENT` | `2` | Concurrent requests (scheduler workers). |
| `GG_CORE_MAX_QUEUE_DEPTH` | `256` | Pending requests. |
| `GG_CORE_MAX_CONNECTIONS` | `64` | Concurrent IPC connections. |
| `GG_CORE_IPC_FRAME_LIMIT` | `16777216` | Maximum framed message, bytes. |
| `GG_CORE_SHUTDOWN_TIMEOUT` | `30` | Graceful drain timeout, seconds. |
| `GG_CORE_SECURITY_INGRESS` / `GG_CORE_SECURITY_EGRESS` | `block` / `redact` | Prompt scanning and output sanitization. |

Explicitly set resource values are strict: an invalid, zero or contradictory value aborts startup rather than falling back to a default. The full list is in [`core-runtime/src/config.rs`](core-runtime/src/config.rs).

## Embed in Rust

Consume the crate as an exact git revision or a vendored path. The embedded API is not yet stable ([#112](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112)).

```toml
[dependencies]
gg-core = { path = "../GG-CORE/core-runtime", default-features = false, features = ["gguf"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use gg_core::engine::InferenceParams;
use gg_core::models::load_model_from_path;
use gg_core::{Runtime, RuntimeConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // base_path is the directory that contains models/ and tokenizers/.
    let runtime = Runtime::new(RuntimeConfig {
        base_path: ".".into(),
        auth_token: "local-application-secret".into(),
        ..Default::default()
    });

    load_model_from_path(
        &runtime.model_loader,
        &runtime.model_lifecycle,
        "models/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        Some("local-model".into()),
    )
    .await?;

    // The Runtime façade is the only inference path. It scans the prompt
    // before inference and sanitizes the output after it.
    let params = InferenceParams { max_tokens: 128, ..Default::default() };
    let result = runtime.infer("local-model", "Explain local inference in one sentence.", &params).await?;
    println!("{}", result.output);
    Ok(())
}
```

This sequence is compile-tested in [`core-runtime/tests/doc_examples.rs`](core-runtime/tests/doc_examples.rs). Use `Runtime::infer` or `Runtime::infer_stream`; the raw engine is crate-private.

## C FFI, Python and raw IPC

- **C FFI** (`--features "ffi,gguf"`): header [`core-runtime/include/gg_core.h`](core-runtime/include/gg_core.h); library `gg_core.dll`, `libgg_core.so` or `libgg_core.dylib`. Call order: `core_config_default` → `core_runtime_create` → `core_model_load` → `core_authenticate` → `core_infer` / `core_infer_streaming` → free results → `core_session_release` → `core_runtime_destroy`. ABI compatibility across pre-releases is not guaranteed.
- **Python** (`--features "python,gguf"`): module `gg_core` with `Runtime`, `Session` and `AsyncSession`. `Runtime(auth_token, base_path=...)`, then `session.load_model("models/<file>.gguf")` registers the model under its file stem, and `session.infer(model_id, prompt)` runs it. There is no published wheel.
- **Raw IPC**: a 4-byte little-endian length prefix followed by UTF-8 JSON. The first message is a token handshake that returns a session ID and protocol version. See [`docs/IPC_PROTOCOL_SCHEMA.md`](docs/IPC_PROTOCOL_SCHEMA.md); the wire types in [`core-runtime/src/ipc/protocol_types.rs`](core-runtime/src/ipc/protocol_types.rs) win on drift.

## Security

Enforced on the serving path: authenticated IPC with brute-force lockout, prompt-injection blocking, PII redaction (including streamed text), loader path confinement and manifest hash checks, request/queue/connection/memory limits, and structured security events. AES-256-GCM model encryption exists as a library but the daemon's load path does not use it. Power-on self-tests are FIPS-informed; GG-CORE holds no FIPS validation.

You still own: a restricted OS identity, host-level network denial, a strong token kept out of logs, filesystem permissions on model directories, model provenance and licensing, and treating model output as untrusted.

Read [SECURITY.md](SECURITY.md) for the full posture and known gaps, and report vulnerabilities through GitHub private vulnerability reporting, not a public issue.

## Performance

Throughput is set mostly by llama.cpp, the model, quantization, context and hardware. No performance or comparative speed claim is qualified for the RC. The one historical figure in the repository (about 40 tokens/s for Qwen 2.5 0.5B Q4_K_M on an Intel i7-7700K) is a single-host measurement from an older build, not a guarantee. See [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for methodology and limits.

## Kubernetes

A Helm chart lives in [`k8s/helm/gg-core`](k8s/helm/gg-core). It is not qualified: installed Kubernetes validation is open in [#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164), and the chart's default image tag predates the RC. Read [docs/operations/QUICKSTART.md](docs/operations/QUICKSTART.md) for its boundary.

## Documentation

| Document | Purpose |
| --- | --- |
| [Architecture index](ARCHITECTURE_INDEX.md) | Where design authority and evidence live |
| [Runtime architecture](docs/architecture/CORE_RUNTIME_ARCHITECTURE.md) | Code-grounded system overview |
| [Security policy](SECURITY.md) | Posture, containment, configuration, known gaps |
| [Release support](docs/RELEASE_SUPPORT_AND_MAINTENANCE.md) | RC scope, smoke test, rollback |
| [Usage guide](docs/USAGE_GUIDE.md) | All consumer surfaces in detail |
| [Feature index](docs/FEATURE_INDEX.md) | Feature to source to test map |
| [Threat model](docs/security/THREAT_MODEL.md) | Attack surfaces and mitigations (last reconciled 2026-07-08) |
| [Changelog](CHANGELOG.md) and [roadmap](ROADMAP.md) | History and planned work |
| [Docs index](docs/README.md) | Which documents are current and which are historical |
| [Repository hygiene audit](docs/REPO_HYGIENE_AUDIT.md) | Stale content, governance state and pending clean-up |

## Development

From `core-runtime/`:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo clippy --features gguf --all-targets -- -D warnings
cargo test --features gguf
```

Repeat for `onnx`, `ffi`, `python` and `advanced` as needed. Real-model GGUF tests need the Qwen 2.5 0.5B fixture under `models/` (tracked with Git LFS).

## Contributing

GG-CORE is Apache 2.0 licensed. Read the [Contributor License Agreement](CLA.md) first. Ground each change in an issue, add a direct test, run the feature-specific checks above, and update the feature index, changelog, security policy or this README when the public contract changes. Keep the C.O.R.E. boundary, fail-loud behavior and the secure façade intact.

## License

Licensed under the [Apache License 2.0](LICENSE).
