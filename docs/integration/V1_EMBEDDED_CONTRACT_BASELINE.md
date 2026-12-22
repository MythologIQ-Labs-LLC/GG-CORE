# GG-CORE Embedded API and IPC V1 Compatibility Baseline

**Scope:** issue [#112](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112), v1.0.0 development. This is an **external-consumer source and wire compatibility baseline**, not a frozen v1.0.0 API, stable C/Python ABI, released SDK, or approval to repin CoreForge.

GG-CORE is an independent upstream inference runtime. The canonical architecture entry point is [ARCHITECTURE_INDEX.md](../../ARCHITECTURE_INDEX.md). Implementation and tests outrank this document; feature inclusion is owned by [#160](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160) and packaged/installed release acceptance by [#161](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161).

## Separate promises by interface

| Interface | Existing source-level surface | What remains unproven |
| --- | --- | --- |
| Embedded Rust | Public Runtime/RuntimeConfig and model-load/lifecycle methods; external integration tests bind selected signatures | Full v1 support list, stabilized struct-extensibility policy, backward upgrade matrix and Rust version guarantees |
| Local IPC | Tagged JSON message V1, handshake, GGUF generation, authenticated model lifecycle, typed ONNX task frames and additive capability frames | Complete producer/consumer version matrix, real packaged typed ONNX serving, strict negative and upgrade tests |
| Capability reporting | Schema version 1 and output-only compiled/detected/loaded capabilities via authenticated IPC | Verified per-model installed support; the qualified set remains empty absent trusted evidence |
| C FFI | Optional ffi feature and repr(C) types | Stable ABI symbol set, binary/header pairing, allocator and object-lifetime contract, installed cross-version proof |
| Python | Optional PyO3 python feature | Published wheels and CPython/platform ABI support matrix |
| Distribution | Current Cargo crate version 0.10.0-rc.1 and immutable published release candidate | Exact-version consumable artifact and independent rollback proof; tracked by [#113](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/113) |

**Version distinctions:** IPC V1, backend capability schema v1 and crate/release version are separate identifiers. Do not infer support or compatibility from matching numbers. The default inference boundary remains offline-first authenticated IPC without an implicit HTTP/network listener.

## Executable evidence inventory

- The preexisting external-crate test in core-runtime/tests/public_api_compat_test.rs binds historical model loading and unload signatures. It does not freeze all public Rust items.
- The protocol compatibility module documents the owner-approved non-exhaustive IpcMessage enum; external Rust matches must retain a wildcard arm. Adding an enum variant under this rule does not by itself guarantee compatibility for arbitrary old wire decoders.
- **New:** core-runtime/tests/public_contract_v1_test.rs externally binds embedded constructor/dispatch signatures and checks old V1 handshake optional defaults, additive capability frame tags, existing typed embedding request shape and nonqualified capability metadata.
- The previously merged #49 server-capability tests exercise the actual authenticated connection path, including unauthenticated refusal and malicious client-sent capability data rejection. These are not replaced by serialization fixtures.

New tests are **proposed until CI passes on the exact PR head**. Source compilation, passing CI, real-model serving, packaged acceptance and release approval are separate milestones.

## Compatibility rules pending final owner approval

1. Explicitly decide which Rust functions, public structs, feature combinations and target toolchains belong to the supported v1 API. A public Rust field is not automatically a long-term stability promise.
2. Do not silently remove or change an approved signature, JSON field meaning, error code or historic V1 frame. Preserve optional defaults for older messages.
3. New message types remain opt-in or negotiated. Never send unsolicited new frames to an old client that cannot decode them.
4. Keep Rust source compatibility, IPC wire compatibility, C ABI, Python ABI and signed binary identity separate; passing one is not proof of the others.
5. Never accept user-provided capability claims as qualification authority. Model and accelerator support require exact installed evidence.
6. Apply the final owner inclusion matrix before v1 API freeze; all promised surfaces need explicit negative, cross-version and rollback tests.

## Pre-v1 audit timestamp source-API migration (#213 / PR #215)

A direct `chrono` dependency triggered unmaintained-crate advisory `RUSTSEC-2026-0543` (maintenance, not an established exploit). PR #215 replaces it with `time` and a resolved `Cargo.lock`; the enforced supply-chain test now uses `--locked`.

**Deliberate breaking Rust source change:** the public `security::AuditEvent.timestamp` field and `security::audit::AuditLogger::get_events_by_time` arguments change from `chrono::DateTime<Utc>` to `time::OffsetDateTime`. An external Rust caller compiled against the old types must update source and use `time`. This is acceptable only under the **unfrozen v1 Rust API** review, never a claim of backward compatibility with already compiled binaries or v0.10.0-rc.1 source consumers. No C ABI/IPC field contract is intentionally changed by this migration.

**Preserved historical audit behavior:** RFC3339 timestamp strings with UTC `Z` and fractional precision deserialize, and offsets such as `-05:00` normalize to UTC on read. Serialized audit timestamps are always canonical UTC even when an external caller assigns a non-UTC `OffsetDateTime`. Human audit logs label UTC **only after conversion**. External-crate tests in `core-runtime/tests/audit_timestamp_compat_test.rs` cover offset normalization, fractional precision, malformed input rejection, time-range comparison and exported JSON.

This is **source/wire test coverage**, not an installed compatibility claim. Before the v1 stable API freeze, #112 must enumerate the exact retained Rust signatures, and consumer migration notes must accompany a versioned SDK. The existing immutable RC1 tag/binaries are unchanged.

## Prepared GGUF contexts on embedded loads (#226 worker context reuse)

The worker-context-reuse change (`GGUF_WORKER_CONTEXT_REUSE_PLAN.md`, plan v4, L3 audit PASS) changes embedded GGUF behaviour in four deliberate ways. All of them are *unfrozen v1* changes and need owner acceptance before merge.

- **Admitted embedded loads.** FFI `core_model_load` and Python `load_model` now use the same admitted sequence as the daemon (`models::prepare_model_with_spec`):
  1. a file-size reservation;
  2. a weights-only dispatch;
  3. a reservation of weights plus `max_concurrent` contexts **before** any context exists;
  4. preparation, then registration.

  Before this change, embedded working memory was not accounted for. A load whose weights fit but whose weights plus the pool do not now fails explicitly. The error codes are unchanged: path errors keep their `LoadError` codes, while backend and lifecycle failures (including a pool that does not fit) are `ModelLoadFailed`. Python backend failures still raise `InferenceError`.
- **Threads.** Each embedded context keeps the V7 single-context thread count (`threads_split = 1`). A single embedded caller keeps its full threads. At full embedded concurrency the CPU is oversubscribed exactly as today, where every call already used all threads.
- **Bounded concurrency.** Embedded GGUF concurrency is now bounded by the `max_concurrent` prepared contexts; before, it was unbounded and each call was unreserved. A call beyond that bound waits for a context. The wait can be cancelled and is capped at 30 s or the request's own deadline; when it ends, the call is refused with an explicit, retryable error. No call creates a context inline.
- **Public `GgufGenerator::load`.** It prepares `GgufConfig::n_contexts` contexts (default 1) without admission, for tests and unlimited use. A lifecycle with resource limits refuses such a model (`LoadFailed`). `load_gguf_model` and `load_model_dispatch*` return an **unprepared** model whose requests fail until `Model::prepare_slots` runs.

## Remaining dependencies and exit criteria

- [#160](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160): owner-approved supported API, language, platform and model/task matrix.
- [#114](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/114): reusable external conformance harness and actual producer binaries.
- [#113](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/113): exact-version distribution and rollback.
- [#171](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/171) and [#137](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/137): real typed ONNX IPC serving and secure A-to-B-to-A model lifecycle.

Do not close #112 merely because this initial baseline merges. Close only after the supported public surface is approved, exact-head compile/wire/ABI tests satisfy that surface and independent review verifies compatibility. No v1.0.0 release or CoreForge pin change is authorized here.

## Pre-v1 CLI status latency quantile truthfulness (#112)

The status producer's authenticated IPC histogram contains only count, sum,
minimum and maximum. It cannot determine the observed P50/P95/P99 distribution.
Previously `p50_latency_ms` was the minimum and P95/P99 were computed as
`max * 0.95` / `max * 0.99`; these are **not measured percentiles**.

The proposed correction publishes **JSON `null`** and human-readable **N/A**
until observed percentile data exists. The public Rust `RequestStats` fields
change from `f64` to `Option<f64>`. This is a deliberately **breaking pre-v1
Rust/source and strict JSON-reader change**, not a compatible addition:
downstream consumers expecting non-null numbers must migrate. New optional
readers still accept valid legacy numeric JSON. The external consumer test
in `core-runtime/tests/public_status_quantiles_test.rs` enforces
this directionality with separate null and legacy numeric reader tests. Current IPC inference frames and measurement collectors
are not changed by this PR.

The owner approved this intentional pre-v1 compatibility change on 2026-12-04
([#112 decision](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112#issuecomment-7423749085)).
Implementation remains staged, not admitted. Approval does not grant release GO,
claim percentile instrumentation, or justify a performance comparison. Actual experimental
benchmarks remain in the secured packaged IPC bench and #156/#196, with
precise sample-count/metric-definition limitations.

### Consumer migration and exact qualification

- A missing measurement is not zero. Rust readers use `Option<f64>`; JSON
  readers accept `null` and render unavailable values without numeric coercion.
  New readers can decode legacy numeric values, but historical estimates are
  not retroactively genuine observations. Do not rewrite historical artifacts.
- Source candidate `f0dae31d46a830c9384f594957ec4daa541d3184` retains the reviewed
  producer and external-consumer test blobs; reconciled test modules and current
  integration still require execution. Local Python 3.13.5 checker and test blobs
  matched repository Git IDs `80fd45e64f6c5168f4d91cfd743fea30f8826699` and
  `173b4529b322a1ba66e10b579126ecc064ac5e41`: 5/5 methods passed, including 14
  malformed/refusal subcases; py_compile passed. Mocked invocations are not
  installed acceptance.
- Organization default-branch searches for the three field names and RequestStats
  found producer/tests, separate deployment-debug P99, and historical CoreForge
  terminal-status JSON. At CoreForge alpha/1 `e8e84951301ead4b029e24a32b95a2816c077bff`,
  inspect sidecar client/wire/backend/identity, in-process backend, lifecycle,
  GGCoreBridge and its contract test: no direct percentile fields or RequestStats
  references. This bounded source inspection is not exhaustive dependency or
  installed-consumer verification. No downstream source, pin or release changed.
- Next gated allocation: exact source identity, fmt, strict default and
  onnx/gguf/ffi Clippy, default and advanced status tests, external public
  status quantile tests, adaptive binding-memory regression, Python checker
  tests; preserve logs and failure dispositions. Existing independent risk
  review and integrated/installed authenticated CLI acceptance remain mandatory.
  Do not launch additional hosted allocation without explicit charter authority.
  Keep #112 open for other compatibility obligations and #268 open until admission.

## Campaign A evidence reconciliation (2026-12-06)

The nullable quantile contract decision is **approved**, not an outstanding owner choice. The [December 4 owner decision](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112#issuecomment-7423749085) explicitly approves `Option<f64>`, JSON null and human N/A; other compatibility choices are not implied. [Linux run 47570529537](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47570529537) at source `159f29c2901ca94fc27f4d1c4685dae2513ca5f4` passed both external status quantile tests. The retained Windows producer `bc0cebd3b714e42958bb61d71e8c281acc04de4e` and this staged source share status.rs blob `a049703959199868acef66e9545a0995e02c71f5`, status_format.rs `af8ee286f599fd375da525ce777c17fe42d7ebe7`, status_contract_tests.rs `063d1cc1c80e6c6e8dadfee69c29e53a8c2c72aa`, and public_status_quantiles_test.rs `397306164ae6b171eda490f5a206fb9e3df4304c`. Source evidence is not a substitute for installed authenticated status compatibility/rollback proof.

The existing embedded load interface derives registry IDs from model filename stems, not directory or manifest identity. Distinct ONNX file stems matching their manifest IDs are required for the tested simultaneous embedded loads. [C qualification 47685344375](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47685344375) passed 21/21 checkpoints after this correction; prior failed same-stem run 47679869295 remains evidence. No public ABI semantic change is proposed here. [Python SDK 47691171501](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47691171501) passed all 15 external tests with zero skips against a separately built locked wheel from the retained producer source, not the retained CLI archive. The exact successful test-only portability blob is incorporated here; only parameter IDs change, not assertions or inputs. Wheel reproducibility, retention, clean offline dependency closure, supported-platform matrix and independent review remain outstanding.

[Installed journey 47588528406](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47588528406) passed 18/18 Windows cells. These are scoped hosted receipts, not owner-approved stable v1 or authority to merge/release. Keep #112 open until all required compatibility acceptance is complete.

## Surface reconciliation at `302445ec` (2026-12-22)

Static source review of the integrated line `int/d1-d8-convergence` at `302445ec6e7bfb71dafc0c8b908c18b5e8750b3f`. No compiler, native library, wheel or model ran for this section.

| Surface | Reconciled fact at this source | Open before a stable claim |
| --- | --- | --- |
| C header | `include/gg_core.h` SHA256 `51d2647c…18eb` is byte-identical to the header in the qualified `bc0cebd3` and `28ef4147` packages. Its 31 `core_*` declarations equal the 31 `#[no_mangle]` exports in `src/ffi`, and the 19 `CoreErrorCode` values equal `src/ffi/error.rs` | No version macro or `core_version` export, so a C consumer cannot check header/library pairing. 36 crate constants are emitted as bare macros, and most (`EXIT_HEALTHY`, `PAGE_TOKENS`, `N_UBATCH`, …) are not FFI contract. Regeneration on this source is not run |
| C library | `src/ffi` is unchanged since `bc0cebd3` | The binary differs: `tokenizers` 0.21→0.23, `thiserror` 1→2 and the pinned `llama-cpp-2` Git source changed after `28ef4147`. The Windows package still ships no `gg_core.dll.lib` |
| Python | `src/python` and `python/gg_core` are unchanged since `bc0cebd3`, apart from the stub fix below. Wheel version comes from `Cargo.toml` | `AsyncSession.__aenter__`/`__aexit__` return plain values, so `async with` is expected to fail; `load_model`/`unload_model` lifecycle refusals raise builtin `RuntimeError`, not `ModelError`; `StreamingIterator` is registered but no method returns it. None is covered by an installed test |
| Rust | `src/lib.rs` and the four external compatibility tests are unchanged since `28ef4147` | Every module is `pub` and `Runtime`/`RuntimeConfig` expose all fields without `#[non_exhaustive]`; the supported item list is not yet owner-approved |

Corrected here: the `StreamingResult` stub declared `token` and `index`, which do not exist; the class exposes `text`, `is_final` and `error`. The wheel project URLs pointed at a different repository. `core-runtime/scripts/test_sdk_surface_contract.py` now guards header/export identity, frozen export names and error values, and stub/PyO3 agreement without a build. `core-runtime/examples/python/typed_consumer.py` is an unexecuted consumer reference.

**Evidence applicability.** Hosted Windows receipts for C (`47573271454`, `47685344375`) and Python (`47691171501`) were produced from `bc0cebd3`, and the Linux development receipt from `467ced45`. `467ced45` shares `Cargo.toml`, `Cargo.lock`, the FFI/Python sources and all compatibility tests with this source but differs in 31 runtime files. These receipts describe their own sources. With `--platform-matrix`, `conformance_receipts.py` reports all 31 cases `NOT_RUN` for `302445ec`; macOS has no installed C or Python consumer receipt at any source.
