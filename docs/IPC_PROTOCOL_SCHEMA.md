# GG-CORE IPC Protocol Schema v0.10.0-rc.1

**Updated**: 2026-11-04 (v0.7.0 contract frozen 2026-02-19; v0.9.0 adds model lifecycle messages; v0.10.0-rc.1 tightens the trust boundary — wire format unchanged)
**Protocol Version**: V1 (JSON encoding)
**Status**: Streaming enabled; authenticated model lifecycle; token required

## v0.10.0-rc.1 Changes (additive: two new `error_code` values)

- The daemon **refuses to start with an empty token**; a client must send the configured `CORE_AUTH_TOKEN` in `handshake`. (`GG_CORE_ALLOW_INSECURE_NO_AUTH=1` is a logged development-only exception.)
- A session is bound to the connection that completed the handshake: `inference_request`, `cancel_request`, `warmup_request`, `model_load_request`, `model_unload_request` and `model_release_wait_request`, `model_switch_request`, and `model_switch_status_request` must travel on that connection. `health_check`, `metrics_request`, `models_request` and the observability messages remain unauthenticated read-only probes. Warmup performs actual inference and therefore requires authentication.
- `stream_chunk.error` is set (with `is_final: true`) for unknown model, validation and engine failures, and `inference_response.error`/`error_code` carries structured non-streaming failures (`admission_rejected`, `execution_failed`, `model_not_loaded`, `input_invalid`, `shutting_down`, and new in this release `cancelled`, `deadline_exceeded`). A client must treat either as a failed request; a client with a closed enum of codes must accept the two new values.
- Non-streaming requests honor `timeout_ms` as a wall-clock deadline (queue wait, prompt prefill and generation) and can be cancelled by `cancel_request` on the same connection or by disconnect while they run. A stopped request answers `inference_response{error, error_code: "cancelled" | "deadline_exceeded", output: "", tokens_generated: 0}`, never a partial success. Responses to concurrent non-streaming requests on one connection may arrive in completion order; match them by `request_id`.
- Transport: the Unix socket is created `0600`; the Windows named pipe is created with `FILE_FLAG_FIRST_PIPE_INSTANCE` and rejects remote clients.
- Build provenance: `gg-core-cli version --json` and `status --json` carry `version`, `commit`, `build_date`, `rust_version`; `version --json` adds compiled `features`, `protocol_version` and `target`.

## Development interop additions (additive V1; not yet qualified)

All four are optional fields or feature-gated frames. An old client parses a
new daemon's replies (unknown keys are ignored) and a new client parses an old
daemon's replies (every new field is optional). Unpinned requests and plain
replies keep their exact earlier wire shape.

- **Usage accounting.** `inference_response` may carry `prompt_tokens`,
  `completion_tokens` and `finish_reason`; terminal `stream_chunk` frames may
  carry `finish_reason`, and the clean completion frame also `prompt_tokens`
  and `completion_tokens`. See [Inference Response](#inference-response).
- **Artifact-set pin.** `model_load_request` and `model_switch_request` accept
  `artifact_manifest` + `artifact_set_sha256`. See
  [Model Lifecycle](#model-lifecycle-v090-authentication-required).
- **Adaptive status.** Authenticated, read-only `adaptive_status_request`,
  advertised as `adaptive_status_v1`. See
  [Adaptive tier status](#adaptive-tier-status-additive-v1-authenticated-read-only).
- **C header.** `include/gg_core.h` is generated as C (cbindgen
  `language = "C"`); enumerators are prefixed (`CoreErrorCode_Ok`). C++ callers
  that wrote `CoreErrorCode::Ok` must update. FFI usage:
  `core_infer_with_usage` + `CoreInferenceUsage` (`CoreInferenceResult` is
  unchanged).

---

## Overview

GG-CORE (Greatest Good - Contained Offline Restricted Execution) uses a named pipe IPC protocol for all communication. This document specifies the wire format and message schemas that integrators must implement.

## Transport Layer

| Property | Value |
|----------|-------|
| Transport | Named pipes (Windows) / Unix sockets (Linux/macOS) |
| Encoding | JSON (UTF-8) |
| Framing | 4-byte little-endian length prefix |
| Max Message Size | 16 MB |

## Authentication

All sessions begin with a handshake exchange:

```json
// Client → Server
{
  "type": "handshake",
  "token": "<auth_token>",
  "protocol_version": "V1"
}

// Server → Client
{
  "type": "handshake_ack",
  "session_id": "<uuid>",
  "protocol_version": "V1",
  "features": ["typed_inference_v1", "selection_trace_v1", "structured_inference_v1", "tool_intent_v1"]
}
```

`features` lists additive protocol features of this daemon build (absent or empty from older daemons). `structured_inference_v1` and `tool_intent_v1` appear only in builds with the `gguf` feature.

## Message Types

### Inference Request

```json
{
  "type": "inference_request",
  "request_id": 1234,
  "model_id": "phi-3-mini",
  "prompt": "Explain quantum computing in simple terms.",
  "parameters": {
    "max_tokens": 256,
    "temperature": 0.7,
    "top_p": 0.9,
    "top_k": 40,
    "stream": false,
    "timeout_ms": 30000
  }
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| request_id | u64 | Yes | Unique request identifier |
| model_id | string | Yes | Registered model name |
| prompt | string | Yes | Text prompt (non-empty) |
| parameters.max_tokens | u32 | No | Max tokens to generate (default: 256) |
| parameters.temperature | f32 | No | Sampling temperature (default: 0.7) |
| parameters.top_p | f32 | No | Nucleus sampling (default: 0.9) |
| parameters.top_k | u32 | No | Top-k sampling (default: 40) |
| parameters.stream | bool | No | Enable streaming (default: false) |
| parameters.timeout_ms | u64 | No | Wall-clock request deadline in ms, `0` rejected. Streaming default 30000; non-streaming: no deadline when omitted |

### Inference Response

```json
{
  "type": "inference_response",
  "request_id": 1234,
  "output": "Quantum computing uses quantum bits...",
  "tokens_generated": 42,
  "finished": true,
  "error": null
}
```

| Field | Type | Description |
|-------|------|-------------|
| request_id | u64 | Matches request |
| output | string | Generated text |
| tokens_generated | u32 | Number of tokens produced |
| finished | bool | True when generation complete |
| error | string? | Error message if failed |
| prompt_tokens | u64? | Additive. Tokenized prompt length, when the backend measured it (GGUF generation). Omitted when unknown. |
| completion_tokens | u64? | Additive. Generated tokens (equals `tokens_generated`) on success. Omitted on failures and from older daemons. |
| finish_reason | string? | Additive. `stop` (end-of-generation token), `length` (`max_tokens` or the context window), `cancelled`, `deadline` (`timeout_ms`), `error`. Failures carry `cancelled` / `deadline` / `error` from `error_code`. Omitted when unknown. |

Usage values are backend-reported facts, never estimates; a client must treat
an absent field as unknown, not as zero. Typed embedding/classification
replies carry no token counts (the engine does not report them).

### Health Check

```json
// Request
{ "type": "health_check", "check_type": "Liveness" }
{ "type": "health_check", "check_type": "Readiness" }
{ "type": "health_check", "check_type": "Full" }

// Response
{
  "type": "health_response",
  "check_type": "Liveness",
  "ok": true,
  "report": null
}
```

**Check Types**:
- `Liveness`: Process alive check
- `Readiness`: Model loaded and ready
- `Full`: Complete health report

### Metrics Request

```json
// Request
{ "type": "metrics_request" }

// Response
{
  "type": "metrics_response",
  "total_requests": 1000,
  "successful_requests": 990,
  "failed_requests": 10,
  "average_latency_ms": 150.5,
  "tokens_generated": 50000,
  ...
}
```

### Models List

```json
// Request
{ "type": "models_request" }

// Response
{
  "type": "models_response",
  "models": [
    {
      "handle_id": 1,
      "model_id": "local-model",
      "name": "phi-3-mini",
      "format": "gguf",
      "size_bytes": 2147483648,
      "memory_bytes": 3221225472,
      "state": "ready",
      "request_count": 100,
      "avg_latency_ms": 145.2,
      "loaded_at": "2026-02-19T10:30:00Z"
    }
  ],
  "total_memory_bytes": 3221225472
}
```

| Field | Type | Description |
|-------|------|-------------|
| handle_id | u64 | Internal model handle (the `expected_handle` of a cold switch) |
| model_id | string, optional | Lifecycle model ID (the `from_id` of a cold switch). Additive (WS2): sent only to authenticated sessions and only for loaded (not unloading) models; absent from older daemons. It differs from `name` when a model was loaded with an explicit ID. |
| name | string | Display name (the model file stem) |
| format | string | Model format (gguf, onnx) |
| size_bytes | u64 | File size on disk |
| memory_bytes | u64 | Runtime memory usage |
| state | string | loading, ready, unloading, error |
| request_count | u64 | Total requests processed |
| avg_latency_ms | f64 | Average inference latency |
| loaded_at | string | ISO 8601 timestamp |

### Warmup Request

```json
// Request
{
  "type": "warmup_request",
  "model_id": "phi-3-mini",
  "tokens": 1
}

// Response
{
  "type": "warmup_response",
  "model_id": "phi-3-mini",
  "success": true,
  "error": null,
  "elapsed_ms": 150
}
```

Warmup initiates a real one-token inference and requires the authenticated session on the same connection.

### Cancel Request

```json
// Request
{ "type": "cancel_request", "request_id": 1234 }

// Response
{
  "type": "cancel_response",
  "request_id": 1234,
  "cancelled": true
}
```

### Streaming Inference

To enable streaming, set `stream: true` in the inference request parameters:

```json
// Request with streaming
{
  "type": "inference_request",
  "request_id": 1234,
  "model_id": "phi-3-mini",
  "prompt": "Hello",
  "parameters": {
    "max_tokens": 100,
    "stream": true
  }
}

// Server sends sanitized text chunks. On the secure serving path the
// runtime detokenizes in-process and emits SANITIZED TEXT — raw token IDs
// never leave the runtime (`token` is 0 on text chunks). Completion is a
// distinct final frame.
{ "type": "stream_chunk", "request_id": 1234, "token": 0, "text": "Hello", "is_final": false, "error": null }
{ "type": "stream_chunk", "request_id": 1234, "token": 0, "text": " world", "is_final": false, "error": null }
{ "type": "stream_chunk", "request_id": 1234, "token": 0, "is_final": true, "error": null }
```

| Field | Type | Description |
|-------|------|-------------|
| request_id | u64 | Matches original request |
| token | u32 | Token ID (0 on sanitized-text chunks) |
| text | string? | Sanitized text segment (absent on the final frame) |
| is_final | bool | True on last chunk |
| error | string? | Error message if failed |
| finish_reason | string? | Additive, terminal frames only: `stop` or `length` on the clean completion frame (`is_final:true`, no `error`), `cancelled` and `deadline` on the relay's stop terminals, `error` on every other error terminal. Omitted when unknown. |
| prompt_tokens | u64? | Additive, clean completion frame only: tokenized prompt length measured by the GGUF streaming generator. Omitted when unknown and on error terminals. |
| completion_tokens | u64? | Additive, clean completion frame only: generated tokens, the end-of-generation token excluded (the unary `completion_tokens` rule). Omitted when unknown and on error terminals. |

**Cancellation**: send `cancel_request` on the **same authenticated connection** while the stream is active. The daemon answers `cancel_response{cancelled:true}` and the stream ends with exactly one `stream_chunk{is_final:true, error:"…cancelled…"}`; no data frame follows the acknowledgment. `cancelled:false` means the ID was unknown or already finished. A streaming `request_id` that is still active on the connection cannot be reused (`error{code:409}`). A stream whose `timeout_ms` elapses — while queued, during prompt prefill, or during generation — ends the same way with `error:"stream deadline exceeded…"`; `timeout_ms:0` is rejected. Non-streaming requests are cancellable the same way (`cancel_response{cancelled:true}` followed by `inference_response{error_code:"cancelled"}`), are cancelled by disconnect, and on `timeout_ms` expiry answer `inference_response{error_code:"deadline_exceeded"}` at the deadline. Native work stops at the next checkpoint: before context creation, between prompt-prefill decode chunks (at most 512 tokens each), and before every generated token; the context, KV cache, queue slot and memory reservation are released then.

### Model Lifecycle (v0.9.0; AUTHENTICATION REQUIRED)

Load and unload mutate runtime state and are accepted only on a connection
with a completed handshake. Failures (rejected path, duplicate id, missing
backend) come back as `success: false` responses — the connection stays
open; only authentication failures terminate it.

```json
// Client → Server (path is relative to the daemon's base path; validated
// server-side against the models/ + tokenizers/ allowlist)
{ "type": "model_load_request", "path": "models/qwen.gguf", "model_id": "local-model" }

// Server → Client
{ "type": "model_load_response", "success": true, "model_id": "local-model", "handle_id": 1 }
{ "type": "model_load_response", "success": false, "error": "path rejected: ..." }

// Client → Server
{ "type": "model_unload_request", "model_id": "local-model" }

// Server → Client
{ "type": "model_unload_response", "success": true, "model_id": "local-model" }
{ "type": "model_unload_response", "success": false, "model_id": "ghost", "error": "lifecycle: model not loaded: ghost" }
```

**Artifact-set pin (additive, #50).** `model_load_request` and
`model_switch_request` accept two optional fields, given together or not at
all:

```json
{ "type": "model_load_request", "path": "models/qwen.gguf", "model_id": "local-model",
  "artifact_manifest": "models/qwen.inventory.json",
  "artifact_set_sha256": "<64 lowercase hex: SHA-256 of the manifest bytes>" }
```

- `artifact_manifest` is base-path relative and confined like a model path
  (`models/` or `tokenizers/`, no link components); it is opened without
  following links and read up to 1 MiB (`MAX_ARTIFACT_MANIFEST_BYTES`).
- Its SHA-256 must equal `artifact_set_sha256` before the backend loads
  anything. After the canonical load, every listed asset is verified and the
  inventory's single `weights` entry must name exactly the request's `path`
  (same base-path-relative spelling) and the digest recorded for the loaded
  bytes.
- Any refusal refuses the load: `model_load_response{success:false}` and
  nothing is registered. A half pin, empty path or non-lowercase digest is
  refused without touching the filesystem.
- For a switch the pin applies to `to_path` only: the manifest digest is
  checked before the source is unloaded (a mismatch is `refused`, source
  still serving), and the full binding after the target loads (a failure
  rolls back like any target failure). Rollback reloads are not pinned.
- A bound set is recorded with the loaded source and re-verified on recovery
  reloads; a set that no longer verifies is dropped, not trusted.

CLI: `models load <path> [--id ID] [--artifact-manifest P --artifact-sha256 H]`
and the same two flags on `models switch`.

**Capability snapshot (additive in V1, authenticated; #49/#50).** `capabilities_request` (no fields) answers `capabilities_response { snapshot }` on an authenticated session. Unauthenticated callers get `error{code:401}`, after which the connection closes.

The snapshot is read-only JSON. `snapshot.schema_version` is the **capability schema version** (currently 1), not the IPC protocol version. Its fields are separate facts, and none is inferred from another:

| Field | Meaning |
|---|---|
| `compiled` | Backends and the exact task × target paths built into this binary. This is not a support claim. |
| `loaded` | Each serving model's `model_id`, `handle_id`, detected `backend` (or `null`), and `paths` (its declared tasks that the detected backend serves). A model of unknown backend lists `declared_only_paths` instead. |
| `hardware` | `logical_cpus`. `accelerators: null` means "not reported", not "none present". |
| `qualified` | Evidence-qualified cells. Empty until a trusted evidence registry exists. |
| `operator` | `offline_only`, `network_listener`, `auth_required` (from configuration), and `budget` (`null` when no budget is configured). |

GPU serving is never inferred from detection or build features, and ONNX generation is never inferred from embedding or classification. A client-sent `capabilities_response` is refused with `error{code:400}`, the connection stays open, and nothing is ingested.

**Selection trace (additive in V1, authenticated; #50).** `selection_trace_request` asks the daemon to explain which loaded model it would choose for a task, and why each candidate was refused. The answer is advisory: it never loads, unloads, switches, reserves memory or runs inference, and it is never authority for `models load` or `models switch`. Daemons that support it advertise `selection_trace_v1` in `handshake_ack.features`; clients should check for it before sending the frame.

```json
// Client → Server (only task is required; unknown fields are refused with 400)
{ "type": "selection_trace_request", "task": "text_generation",
  "preference": "fastest_eligible", "require_streaming": false,
  "allowed_model_ids": ["local-model"], "quality_floor_bps": 0,
  "max_model_memory_bytes": 4294967296, "max_estimated_total_ms": 30000 }

// Server → Client
{ "type": "selection_trace_response", "trace": { "schema_version": 1, "advisory": true, ... } }
```

| Request field | Meaning |
|---|---|
| `task` | `text_generation`, `embedding` or `classification` (target is always CPU) |
| `preference` | `fastest_eligible` (default), `prefer_ready_resident` or `require_ready_resident` |
| `allowed_model_ids` | Host allow-list, up to 64 ids of 1–256 bytes. Absent: every loaded model that serves the task |
| `quality_floor_bps` | 0–10000; absent means 0 |
| `max_model_memory_bytes` | Nonzero; effective ceiling is the smaller of the host limit and configured daemon budget; unlimited only if both are absent |
| `max_estimated_total_ms` | Nonzero; absent means unlimited |

The CLI accepts `--quality-floor-bps`, `--max-model-memory-bytes` and `--max-estimated-total-ms` as unsigned decimal integers, using the same validation as IPC. The request carries host policy only. Every candidate is built from the daemon's own capability snapshot, so a client cannot supply quality, latency, custody or readiness evidence. Because no trusted evidence registry exists yet, every candidate is currently refused as `unqualified` and the action is a refusal. That is the truthful answer, not an error.

| Trace field | Meaning |
|---|---|
| `schema_version` | Trace schema version (1), not the IPC protocol version |
| `advisory` | Always `true` |
| `task`, `target`, `preference` | The inputs the plan used (`target` is `cpu`) |
| `cooldown_evaluated` | Always `false`: switch cooldown is not consulted |
| `evidence_source` | `daemon_capability_snapshot` |
| `runtime_sha256` | SHA-256 of the daemon executable file, hashed once (no-follow, exact length) on first use; `null` when it could not be hashed. Identifies the runtime build the trace came from; it is not proof of the mapped image |
| `environment_sha256` | SHA-256 of the daemon's canonical environment identity (target triple, compiled features, locked native dependency versions, OS kernel release, CPU vendor and usable SIMD features, compiled accelerator paths, sandbox mode, effective resource-config digest), computed once at boot; `null` when not computed. Only the digest is emitted, never the facts. GPU driver versions are not covered |
| `hardware` | `logical_cpus` and the `cpu`/`cuda`/`metal` target availability only. Live budget headroom and the CPU architecture are never reported |
| `excluded` | Loaded models that never reached the planner, with `reason` `unknown_backend` or `task_not_served` |
| `assessments` | One per candidate: `model_id`, `custody_verified`, `refusal` (or `null`), `estimated_total_ms`. `custody_verified` is `true` only when an operator load recorded a verified source (digest and file identity) for exactly that model's current handle; embedded and FFI loads report `false`. It is reported whatever refusal takes precedence |
| `action` | The planner's action. With the trace's fixed policy it is always `{ "refuse": "<reason>" }` |

Unauthenticated callers get `error{code:401}` before any validation, and the connection closes. Invalid policy on an authenticated session gets `error{code:400}` and the connection stays open. A client-sent `selection_trace_response` is refused with `error{code:400}`, and nothing is ingested. When a future evidence registry lets candidates reach the memory-headroom checks, the `over_hardware_headroom` and `hardware_headroom_unknown` refusals would reveal shared-budget occupancy. That disclosure must be re-reviewed before such a registry ships.

**Operator serialization and source recording.**
- **One operation at a time:** loads and unloads are serialized with the daemon's other model mutations: startup preload and the authenticated cold-switch coordinator (development branch only; not release-qualified).
- **Busy error:** a request that cannot start within 30 s answers `success: false` with `error: "model operation busy: another load, unload or switch is in progress"`. Retry later.
- **Hashing on load:** every load records the model file's SHA-256 so a later switch can restore exactly that model.
  - A manifest model reuses its verified manifest digest.
  - A manifest-free GGUF file is read in full once more before loading, which adds time proportional to the file size.

**Release of an unloaded instance (additive in V1, authenticated).** An unload answers as soon as the model leaves the registry. A request still running on it keeps the instance — its native memory and resident budget — until that request completes, is cancelled, disconnects or reaches its deadline (streams default to 30 s; non-streaming and typed requests **without** `timeout_ms` have no deadline). Until then `models_request` lists the instance with `state: "unloading"`, its original `handle_id` and metadata `name`, and counts its bytes in `total_memory_bytes`; a load can be refused because those bytes are still charged.

```json
// Client → Server (wait_ms defaults to 0 and is clamped to 120000)
{ "type": "model_release_wait_request", "model_id": "local-model", "wait_ms": 30000 }

// Server → Client
{ "type": "model_release_wait_response", "model_id": "local-model", "released": true, "pending_instances": 0 }
{ "type": "model_release_wait_response", "model_id": "local-model", "released": false, "pending_instances": 1 }
```

`released: true` means no unloaded instance of that id is still held: its last reference was dropped, backend destructors ran and the memory budget was returned (also true for an id with nothing pending). It is not a claim that the operating system reclaimed every page. The wait runs beside the connection reader, so `cancel_request` and disconnects are still served while it is pending; it ends without a response if the connection closes. At most one wait may be pending per connection through completion of its response frame (`error{code:409}` otherwise); without a completed handshake it answers `error{code:401}` and the connection stays open.

**CLI semantics (standalone model release wait):** `models unload <id> --wait-ms N` exits `0` only when `released:true`. A timed-out wait reporting `released:false` exits `4` and prints the remaining instance count to stderr, so scripts cannot mistake pending memory for reclaimed memory. The CLI also rejects a response naming a different model or claiming `released:true` with nonzero `pending_instances` (or `released:false` with zero) as a protocol failure (exit `1`). Exit `1` is unload/auth/protocol failure; exit `3` is connection failure. The legacy `models unload <id>` command without `--wait-ms` retains its original exit contract. These are CLI exit codes, not new IPC protocol error codes.

**Response ordering:** multiple release-wait requests should **not** be pipelined on the same authenticated connection. The server permits at most one active wait; while it is pending, another wait receives `error{code:409}`, but that rejection frame can appear before or after the first wait's response. The 409 error has no request ID. Clients needing independently concurrent waits should use separate authenticated connections and must not assume FIFO response ordering.

**Clients that stop reading (all message types):** the daemon writes inline replies (`cancel_response`, `error` frames and ordinary responses) from the connection's reader. If the client stops reading, the reader waits on that reply, behind any frames already queued for the connection, each bounded by `GG_CORE_STREAM_STALL_MS` (default 5 000 ms). A client that stops reading entirely therefore delays its own later frames by at most that bound. A client that keeps reading slowly can delay them by the number of queued frames times the bound. When a write reaches the bound, the connection is closed. Requests the reader had not yet read, such as a queued `cancel_request`, are never answered: closing the connection cancels all of its requests and release waits instead.

### Cold model switch (development-only additive V1 frames; authenticated)

The model-switch implementation introduced on `feat/v1-switch-ipc-20261114-no-ci` is **not yet qualified for release**. A client must first complete the normal handshake and supply a **fresh cryptographically random** 32-byte (64 lowercase hex) operation ID. The server enforces its format but cannot assess how the caller generated the token. Keep the token secret: it is a reconnect capability in addition to ordinary session authentication.

```json
// Client → Server (authenticated); A's handle comes from a prior model listing
{ "type": "model_switch_request",
  "operation_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "from_id": "a", "expected_handle": 42,
  "to_path": "models/b.gguf", "to_id": "b", "release_wait_ms": 30000 }

// Server → Client: immediate, detached operation status (may still be running)
{ "type": "model_switch_response", "operation_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "phase": "running", "ready": false, "from_id": "a", "to_id": "b" }

// A disconnected client can reconnect with a fresh handshake and query its ID
{ "type": "model_switch_status_request",
  "operation_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef" }
{ "type": "model_switch_status_response",
  "operation_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "phase": "loaded_unverified", "ready": false, "from_id": "a", "to_id": "b",
  "to_handle": 43, "to_backend": "onnx", "to_capabilities": ["embedding"],
  "detail": "registered; target backend onnx; capabilities embedding; task-specific inference readiness is not yet verified" }
```

**Target profile (WS2, additive):** with `loaded_unverified` the status also carries `to_backend` (`gguf` or `onnx`, the backend the canonical loader selected for exactly the verified bytes) and `to_capabilities` (the tasks the loaded target serves). A switch may change the served task, for example from GGUF text generation to an ONNX embedder; these fields, repeated in `detail`, make that explicit. Both are optional and omitted in every other phase, so older clients still parse the response and newer clients still parse an older daemon's.

**Status phases:** `running`, `refused`, `release_pending`, `loaded_unverified`, `rolled_back_unverified`, `rollback_failed`, `unknown`. **No phase presently means operationally ready.** In particular, `loaded_unverified` is not `switched/ready`; a bounded real task-appropriate smoke inference and serving admission/readiness gating are release blockers. Do not market or script this as a completed supported model switch.

**Retry and bounds:** repeating an identical operation ID and request returns the existing status without a second switch; a conflicting payload returns 409. A 64-record journal refuses when full (429), retains active records, and expires completed status after ten minutes; an expired ID stays consumed (409). An invalid operation ID or oversized wait returns 400; no handshake returns 401. A status lookup returns 404 for unknown/expired IDs. `release_wait_ms` must be between 1 and 120000 inclusive. The release policy is not on the wire. Since the S9 owner decision (2026-12-02) the daemon always **drains before unloading**: it stops admitting new requests to the source, waits up to `release_wait_ms` for in-flight ones to finish, then unloads it. If they do not finish in time the switch is `refused` and the source keeps serving under its original handle (target not loaded). `release_pending` remains possible only when an earlier, separately unloaded instance of the same model id is still releasing.

**Restart (WS2, conservative replay):** the daemon keeps the journal in `<base_path>/state/switch-journal.log` (owner-only; one SHA-256-checked record per line; a record that fails its digest is skipped with a security warning). An admission is written durably *before* the switch starts and every outcome after it. After a daemon restart:
- a persisted operation's status is returned, not 404, and its ID can never start another switch (repeat: the persisted status; different payload or expired: 409);
- an operation that was still `running` is **never re-executed**: it reads terminal `unknown` with detail `interrupted by daemon restart; not re-executed; verify loaded models`. The client must check `models_request` (loaded and unloading instances). The daemon **never** restores the source model and **never** replays an interrupted mutation after a restart;
- the ten-minute TTL and the 64-record bound are kept across restarts (wall-clock completion time is persisted);
- at most 1024 operation IDs (live plus tombstones) can ever be consumed, and IDs are never expired silently. At that bound every new switch is refused with `error{code:429, message:"journal_capacity_exhausted: …"}` (logged), across restarts; the daemon offers no purge, and recovery is an explicit operator/owner procedure outside the daemon. The transient 64-live-record limit answers 429 with "retry after a finished operation expires".

**Admission is durable before any mutation.** The operation ID and request are appended to the journal before the switch can unload anything; if that append fails the request is answered 503 and nothing changes.

If the state directory cannot be created, verified, locked, read or compacted at startup, the daemon still starts but refuses new switches with **503** (a consumed ID could otherwise be reused after the next restart); loads, unloads and inference are unaffected. 503 also covers: another process holding the journal's exclusive lock; a group/world-writable or foreign-owned state directory or file (Unix); a file, line or record count over its bound; and a damaged record whose operation ID cannot be recovered (a damaged record whose ID *can* be recovered keeps that ID consumed). An incomplete final line from a crash mid-append is ignored as never written. Embedded (FFI/Python) runtimes that never restore the journal keep the process-local journal.

**Trust boundary:** the per-line SHA-256 detects accidental corruption only. It is not authentication: anyone who can write the owner-only state directory can forge records. The trust boundary is the OS ownership and permissions of that directory, as for the model files.

**CLI (`gg-core-cli models switch` / `switch-status`):** `models switch <from_id> <expected_handle> <to_path> <to_id> [--wait-ms N] [--operation-id HEX64]` generates the operation ID from the OS CSPRNG when none is given and prints it before sending, then polls status on fresh authenticated sessions (bounded total wait) until the phase is not `running`. `models switch-status <operation_id> [--wait-ms N]` reads one status, or polls up to N ms. `models list` shows `HANDLE` and `ID` columns for the arguments. Exit codes:

| Exit | Meaning |
|------|---------|
| 0 | `loaded_unverified` (target registered; readiness not verified) |
| 1 | `refused`, or a protocol/authentication error (including 404/409/429/503) |
| 3 | connection failure or timeout, or still `running` when the client stopped waiting |
| 4 | `release_pending` (source unloaded, target not loaded; no model serves) |
| 5 | `rolled_back_unverified` (target failed; source restored from its verified bytes) |
| 6 | `rollback_failed` (target failed; source not restored) |
| 7 | `unknown` (for example interrupted by a daemon restart) |

A client must not treat a missing response as proof the operation was cancelled: the daemon completes an admitted switch independently. This path does not add HTTP, cloud authority or a new model-loader implementation.

### Structured inference and tool intent (additive V1 frames; authenticated; #315)

Schema-constrained unary generation. GGUF builds advertise `structured_inference_v1` in `handshake_ack.features`; they also advertise `tool_intent_v1` when the restricted tool-intent union below is accepted. A build without `gguf` advertises neither and refuses the frame with `error_code: "unsupported_task"`. A client must check the feature on the same authenticated connection it will use, and must not fall back to `inference_request` when the feature is absent. An advertised feature means the compiled path exists; it is not per-model or hardware qualification.

```json
// Client → Server (authenticated). schema_json is a JSON *string* holding the schema
// document, so duplicate keys stay detectable and integers stay exact.
{ "type": "structured_inference_request",
  "request_id": 1234,
  "model_id": "qwen",
  "prompt": "Reply with JSON: answer is 42 and kind is ok.",
  "schema_json": "{\"type\":\"object\",\"properties\":{\"answer\":{\"type\":\"integer\"},\"kind\":{\"type\":\"string\",\"enum\":[\"ok\",\"retry\"]}},\"required\":[\"answer\",\"kind\"],\"additionalProperties\":false}",
  "parameters": { "max_tokens": 64, "temperature": 0.2, "top_p": 0.9, "top_k": 40, "timeout_ms": 30000 } }

// Server → Client: exactly one response, tagged by outcome.status
{ "type": "structured_inference_response", "request_id": 1234,
  "outcome": { "status": "complete", "json": "{\"answer\":42,\"kind\":\"ok\"}", "tokens_generated": 9 } }

{ "type": "structured_inference_response", "request_id": 1234,
  "outcome": { "status": "refused", "error": "structured execution refused", "error_code": "admission_rejected" } }
```

| Field | Rule |
|-------|------|
| all request fields, all five `parameters` | Required. Unknown fields (for example `stream` or a grammar) are rejected. |
| `model_id` | 1..256 bytes, no control characters. |
| `prompt` | Raw prompt text, at most 64 KiB; no chat template is applied. |
| `schema_json` | At most 16 KiB. The restricted schema contract in [V1_STRUCTURED_INFERENCE.md](integration/V1_STRUCTURED_INFERENCE.md); arbitrary GBNF is never accepted. |
| `max_tokens` | 1..4096. |
| `timeout_ms` | 1..300000. A wall-clock deadline covering queue wait, prefill and generation. |
| `top_k` | At most 2^31-1. `temperature` and `top_p` follow `inference_request` validation. |
| `outcome.status` | `complete` carries `json` (the complete document as text, at most 64 KiB) and `tokens_generated` (1..`max_tokens`); `refused` carries `error` and `error_code`. The two shapes are exclusive; a refusal never carries partial output. |

**Session and lifecycle.** A validated session on the same connection is mandatory, even where legacy request authentication is relaxed (embedded `require_auth: false`): without one the daemon answers `error{code:401}` and closes the connection. Structured requests share the connection's active request IDs (an ID still active answers `error{code:409}`), `cancel_request` (answered by `cancel_response{cancelled:true}`, then the request's `refused` response with `error_code: "cancelled"`), disconnect cancellation, and the shared bounded request queue. Deadline expiry answers `error_code: "deadline_exceeded"`. Responses on one connection may arrive in completion order; match them by `request_id`.

**Error codes** (`outcome.error_code`): `input_invalid` (limits, schema or enqueue validation), `unsupported_task` (no GGUF support compiled, or the model is not a native GGUF model), `admission_rejected` (queue full or working-memory admission refused), `cancelled`, `deadline_exceeded`, `shutting_down`, `model_not_loaded`, `execution_failed` (generation did not complete, output failed the schema or the egress policy, or the worker result was out of contract). `error` strings never contain the prompt, schema diagnostics or generated text.

**Tool intent (`tool_intent_v1`).** The same frames carry a data-only tool proposal when `schema_json` is the root-only `oneOf` union that a host compiles from its tool manifest (`ToolIntentContract`). The completed document is either `{"tool":"none"}` or `{"tool":"<name>","arguments":{...}}` matching exactly that tool's argument schema. It is a suggestion, never an invocation, authorization or trusted result: the daemon holds no tool handlers, credentials or execution authority, and the host must authorize and validate before acting on it.

### Adaptive tier status (additive V1, authenticated, read-only)

Daemons with the adaptive tier selection loop advertise `adaptive_status_v1`
in `handshake_ack.features`; a client must check it first (an older daemon
answers the unknown frame with `error{code:400}`). Unauthenticated callers get
`error{code:401}` and the connection closes, as for every authenticated frame.

```json
// Client → Server
{ "type": "adaptive_status_request" }

// Server → Client
{ "type": "adaptive_status_response",
  "enabled": true, "tiers": ["small", "large"], "current_tier": "small",
  "last_decision": "cooldown",
  "last_switch": { "to_tier": "small", "outcome": "loaded_unverified", "at_unix_ms": 1764720000000 },
  "cooldown_remaining_ms": 4200 }
```

| Field | Type | Description |
|-------|------|-------------|
| enabled | bool | The evaluation loop runs (`GG_CORE_ADAPTIVE_POLICY` loaded with `"enabled": true`). `false` with no policy or a disabled one. |
| tiers | string[] | Policy tier IDs, lowest first; empty without a policy. IDs only: no paths or digests. |
| current_tier | string? | The single resident policy tier at the last evaluation; omitted when none or ambiguous. |
| last_decision | string? | `switch_attempted` or a hold reason: `disabled`, `no_resident_tier`, `ambiguous_resident`, `unverified_custody`, `dwell`, `cooldown`, `window_budget`, `steady`, `at_top_tier`, `at_bottom_tier`, `missing_evidence`, `no_quality_gain`, `below_improvement`, `busy_other_work`, `candidate_latency`, `pending_pinned_work`, `planner`. With a memory gate in the policy, also `host_memory` and `device_memory` (not enough room for the next tier), `host_memory_unknown` and `device_memory_unknown` (the reading is unavailable; no step up), `memory_settling` (room has not yet been sustained), `memory_backoff` (a step up to this tier is paused for one window) and `no_memory_gain` (host memory is low but the lower tier would free nothing; it is also reported in place of the queue hold reason when the queue signals then hold as well). With a `host_memory` gate, `window_budget` can also mean that the window's last switch slot is kept for a memory step down, so an idle step up waits. A client must accept reasons it does not know. |
| last_switch | object? | Last attempt: `to_tier`, `outcome` (switch phase vocabulary: `loaded_unverified`, `refused`, `release_pending`, `rolled_back_unverified`, `rollback_failed`, `unknown`), `at_unix_ms` (wall clock). |
| cooldown_remaining_ms | u64 | Time before the controller's cooldown permits another attempt (0 when none applies). |
| last_switch_trigger | string? | What made the controller propose `last_switch`: `queue_idle` (step up), `queue_pressure` (step down) or `host_memory_low` (step down on sustained host memory shortage). Omitted without a last switch and by older daemons; a client must treat an unrecognised value as `unknown`. `last_switch_cause` is unchanged by it. |
| host_available_bytes | u64? | Host physical memory available at the last evaluation. Only with the policy's `host_memory` gate and a known reading; omitted otherwise (never `null`). |
| device_free_bytes | u64? | Free memory of the one offload device, less the driver reserve, at the last evaluation. Only when the policy's `vram` gate read it; omitted otherwise. |
| memory_low_ms | u64? | How long host availability has stayed below the policy's `low_bytes`; omitted when it is not below it. |
| last_switch_cause | string? | Only when `last_switch.outcome` is `rolled_back_unverified` or `rollback_failed`: `target_hash_mismatch` (the target's bytes failed the daemon's own digest comparison) or `unknown` (any other or unattributed target failure). Read with `last_switch` under one lock; never an error text, path, digest or identifier. Omitted otherwise and by older daemons; a client must treat an unrecognised value as `unknown`. |

The memory fields are additive and optional: an older client ignores them.
A daemon without a memory gate in its policy never sends the three readings
(`host_available_bytes`, `device_free_bytes`, `memory_low_ms`);
`last_switch_trigger` is sent by any daemon that has it, after a switch
attempt, with or without a memory gate. `device_free_bytes` is present only
on an evaluation that read the device: an idle queue with no other work,
past dwell, cooldown and backoff, read at most once per second. The readings
are advisory point-in-time values, not a reservation or a guarantee.

The frame reads state only. It cannot enable, disable, steer or trigger a
switch; adaptive switches remain operator-authority cold switches on the
daemon's own policy. CLI: `models adaptive-status [--json]` (exit 0 read, 1
error/auth/missing feature, 2 usage, 3 connection).

### Observability (unauthenticated, orchestrator pattern)

- `{ "type": "prometheus_request" }` → `{ "type": "prometheus_response", "text": "<prometheus text format>" }`
- `{ "type": "spans_request", "max_count": 100 }` → `{ "type": "spans_response", "spans": [...] }`

### Error Response

```json
{
  "type": "error",
  "code": 400,
  "message": "Invalid parameters: max_tokens must be > 0"
}
```

**Error Codes**:
| Code | Meaning |
|------|---------|
| 400 | Invalid request/parameters |
| 401 | Authentication failed |
| 404 | Model not found |
| 413 | Message too large |
| 500 | Internal server error |
| 503 | Server shutting down |

---

## Breaking Changes History

### v0.6.5 → v0.6.7

| Field | Change |
|-------|--------|
| `prompt_tokens` | **REMOVED** - Use `prompt` (text) |
| `output_tokens` | **REMOVED** - Use `tokens_generated` |

### Migration Notes

**From token-based to text-based protocol**:

```json
// OLD (v0.6.0)
{
  "prompt_tokens": [1, 2, 3, 4, 5],
  "output_tokens": [10, 11, 12]
}

// NEW (v0.6.5+)
{
  "prompt": "Hello, world!",
  "output": "Hi there!",
  "tokens_generated": 3
}
```

---

## Validation Rules

| Field | Validation |
|-------|------------|
| model_id | Non-empty string |
| prompt | Non-empty string |
| max_tokens | > 0 |
| temperature | >= 0.0 |
| top_p | (0.0, 1.0] |

---

## Security Considerations

| Requirement | Implementation |
|-------------|----------------|
| No network | Named pipes only, no HTTP/WebSocket |
| Auth required | Handshake with token before inference |
| Size limits | 16 MB max message size |
| Constant-time auth | Token comparison uses constant-time |

---

## v0.9.0 Changes

### New Features

| Feature | Description |
|---------|-------------|
| **Model lifecycle** | `model_load_request` / `model_unload_request` / `model_release_wait_request` (+ responses); authenticated sessions required |
| **Sanitized streaming** | Stream chunks carry sanitized `text` (token id 0); raw token IDs no longer cross the boundary on the secure path |

### Breaking Changes from v0.7.0

None for existing message types; clients consuming `stream_chunk.token` as
real token IDs on the secure path must read `text` instead.

---

## v0.7.0 Changes

### New Features

| Feature | Description |
|---------|-------------|
| **Streaming inference** | Token-by-token streaming via `stream: true` parameter |
| **Mid-stream cancellation** | Cancel streaming requests with `CancelRequest` |

### Breaking Changes from v0.6.7

None. v0.7.0 is backward compatible with v0.6.7 clients.

---

## Deferred Features (v0.8.0+)

The following features are deferred to future versions:

| Feature | Status | Notes |
|---------|--------|-------|
| **KV cache metrics** | Returns 0 | Requires IPC protocol extension |
| **Memory limit/utilization** | Returns 0 | Requires runtime config exposure |
| **CPU utilization** | Returns 0 | Requires procfs/sysinfo integration |
| **GPU metrics** | Returns null | Requires cuda/metal feature |
| **Event log** | Returns empty | Requires telemetry event buffer |
| **Batch metrics** | Returns 0 | Requires scheduler instrumentation |

These fields are present in `status --json` output but return placeholder values.

---

## Contract Compliance

This schema is FROZEN for consumer integration. Any breaking changes require:

1. Version bump (v0.7.0+)
2. Migration notes with field diffs
3. Backward compatibility period (2 minor versions)

**Schema Hash**: SHA256 of this document for integrity verification.

---

Copyright 2024-2026 GG-CORE Contributors
