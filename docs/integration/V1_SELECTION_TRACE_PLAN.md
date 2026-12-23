# Runtime-emitted model selection trace: plan (#50)

**Risk:** L3. This adds an authenticated IPC frame pair on the security boundary. It has no execution authority: it loads, unloads, switches and reserves nothing.
**Base:** `develop/v1.0.0` at `bda1804`.
**Gap closed:** #50 acceptance "Runtime emits a selection trace explaining why a backend was chosen". The planner (`models::model_selection_policy`) is library-only today. No IPC or CLI caller runs it, so the runtime itself never emits a trace.

## Goal
An authenticated caller can ask the running daemon: "for task T, with my host limits and degraded-mode preference, which loaded model would you pick, and why not each of the others?" The daemon answers with the planner's own per-candidate assessments, the plan action or refusal, and the hardware facts it used.

## Trust model (binding)
- **Evidence is daemon-sourced only.** The request carries host *policy* (task, preference, limits, allow-list). It carries no evidence. `ModelOffer`s are built only from the daemon's own `CapabilitySnapshot` and `HardwareProfile`. The planner's own doc states that evidence cannot be minted by an IPC caller; this design keeps that.
- **Unknown is not good.** No trusted quality, latency, custody or readiness evidence registry exists yet. Each offer therefore has `evidence_qualified = snapshot.qualified ∋ path` (always false today), `custody_verified = false`, `serving_ready = false`, `streaming_supported = false` and every measurement `None`. The trace will truthfully refuse every candidate (`unqualified`) until a reviewed evidence registry populates them. This is the correct output, not a defect.
- **Advisory only.** `allow_resident_reroute`, `allow_cold_switch` and `allow_quality_escalation` are fixed `false`; `current_model_id` is `None`; `pinned_model_id` is `None`. A trace can never be replayed as authority. `models switch` and `models load` keep their own independent checks. The response says `advisory: true`.
- **Cooldown is not evaluated.** No trusted monotonic switch-policy state is reachable from the handler. `cooldown_active = false` and the trace reports `cooldown_evaluated: false`, so a reader cannot mistake it for a switch-policy decision.
- **Output-only response.** `selection_trace_response { trace }` carries opaque JSON produced by serializing Serialize-only types (the `capabilities_response` pattern, C1 of the capability plan). The server never deserializes a trace. A client-sent `selection_trace_response` hits the default arm: `error{code:400}`, the connection stays open, and nothing changes.

## Design
1. **Wire types** (new `ipc/protocol_selection_types.rs`):
   - `SELECTION_TRACE_FEATURE = "selection_trace_v1"`, advertised in `handshake_ack.features` beside `typed_inference_v1`.
   - `SelectionTraceRequest` with `#[serde(deny_unknown_fields)]`: `task: InferenceTask` (required); `preference: DegradedModelPreference` (default `fastest_eligible`); `require_streaming: bool` (default false); optional `allowed_model_ids`, `quality_floor_bps`, `max_model_memory_bytes`, `max_estimated_total_ms`. A forged field such as `offers` or `evidence` fails decode with 400.
   - `validate()`: at most 64 allowed ids, each 1..=256 bytes; `quality_floor_bps <= 10000`; limits nonzero when present. Failure answers `error{code:400}`.
   - `SelectionTraceResponse { trace: serde_json::Value }`.
   - `DegradedModelPreference` gains `Deserialize` (snake_case, same names as its `Serialize`). This is the only change to a planner type.
2. **Pure trace builder** (new `models/selection_trace.rs`): `selection_trace(snapshot, hardware, request_view) -> serde_json::Value`.
   - One offer per loaded model with a known backend. Target is `cpu` (RC scope). The task is the requested task if the model's served `paths` contain it; otherwise the model's first served task, so the planner reports `task_mismatch`.
   - Excluded before planning, with a reason: `unknown_backend` (snapshot `backend: null`) and `no_served_path`.
   - Policy defaults when the host omits a limit: `quality_floor_bps = 0`, `max_model_memory_bytes = budget.max_total_memory` (or `u64::MAX` with no budget), `max_estimated_total_ms = u64::MAX`, allow-list = all offered ids. These defaults grant nothing, because every evidence check still applies.
   - No offers and no explicit allow-list: `refuse: no_eligible_model` without calling the planner (an empty allow-list would otherwise read as `invalid_policy`).
   - Output: `schema_version: 1`, `advisory: true`, `task`, `target`, `preference`, `cooldown_evaluated: false`, `evidence_source: "daemon_capability_snapshot"`, `hardware` (the `HardwareProfile` used), `excluded`, `assessments` (planner `CandidateAssessment`s) and `action` (planner `ModelAction`).
3. **Planner seam:** `plan_model_selection_with_hardware_and_preference(offers, policy, hardware, preference)` in `model_selection_policy.rs`. The existing `…_with_local_limits_and_preference` delegates to it, so behaviour is unchanged. The handler detects hardware once and passes the same profile to the planner and the trace.
4. **Handler** (new sidecar `ipc/handler_selection.rs`): `require_auth` first, then validate, snapshot, detect hardware with `lifecycle.resource_limits()`, build. `handler.rs` gains only the dispatch arm and a call to `handshake_features()`; to avoid growing it, its `classify_tests` module moves to `ipc/handler_classify_tests.rs`.
5. **CLI:** `gg-core-cli models select --task text_generation|embedding|classification [--prefer-degraded fastest_eligible|prefer_ready_resident|require_ready_resident] [--require-streaming] [--allow ID]... [--json]` in new `cli/models_select_cmd.rs`. It handshakes on one connection, demands `selection_trace_v1` (legacy daemon: exit 1, clear message, no request sent), then sends the request. `--json` prints the trace; otherwise it prints a short table. Exit codes: 0 trace received (whatever the action), 1 refusal/protocol/auth, 2 usage, 3 connection.

## Compatibility (#112)
- Additive frames. `IpcMessage` is `#[non_exhaustive]`; the `protocol_compat` doctest and in-crate guard grow to 36 variants.
- Old clients never send the frame. New clients check the feature before sending, so an old daemon is never sent an unknown frame by the CLI.
- `handshake_ack.features` gains one string; existing consumers check membership (`any`), not equality.

## Tests (model-free)
- **Builder (pure):** with no evidence every candidate is `unqualified` and the action is `refuse: no_eligible_model`; `unknown_backend` and `no_served_path` exclusions; the task-mismatch path; defaults from budget; an explicit empty allow-list gives `invalid_policy`; no models gives `no_eligible_model`; `advisory: true`, `cooldown_evaluated: false`; output never contains `use_resident`, `propose_resident_reroute` or `propose_cold_switch` for daemon-built offers.
- **Wire:** request round-trip and defaults; unknown field (`offers`) refused; `validate` bounds; preference names round-trip.
- **IPC** (through the real `handle_connection` test daemon):
  - unauthenticated `selection_trace_request` → 401, then the connection closes;
  - authenticated → `selection_trace_response`, with the stub model excluded as `unknown_backend`;
  - **no mutation:** lifecycle handle id, model count and resource-limit `current_memory` are identical before and after;
  - a client-sent `selection_trace_response` → 400, the connection stays open;
  - the handshake advertises `selection_trace_v1`.
- **CLI:** argument parsing and errors; missing feature refused before sending.

## Razor
New files ≤ 250 lines, functions ≤ 40, nesting ≤ 3. `handler.rs` net shrinks (dispatch arm in, classify tests out). `protocol_types.rs` gains only the two variant lines plus attributes. `main.rs` gains one dispatch arm.

## Not in scope
- A trusted evidence registry (quality, latency, custody, readiness). Until one exists, every trace refuses.
- Acting on a trace, GPU targets, cooldown evaluation, pinning.
- **Re-review required (R2-C6):** once an evidence registry makes offers pass `unqualified`/`unverified_custody`, the `over_hardware_headroom`/`hardware_headroom_unknown` refusals become reachable and disclose shared-budget occupancy. That disclosure must be re-reviewed before such a registry ships.
- Ledger entry: the integrator appends it under the integration lease.

## Not run here
Host cargo build/test is blocked by Application Control. Only `cargo fmt` and `cargo metadata --locked` were run. Compile, clippy and tests are left to the integrator's VM batch.

## Revision 2: remediation of audit VETO (V1–V8)

Revision 1 was VETOed (`docs/archive/agent-staging/AUDIT_REPORT_SELECTION_TRACE.md`). Where this section differs from the sections above, this section governs.

**V1: disclosure.** The trace does **not** emit `HardwareProfile`. The planner still receives the full profile (detected once with `lifecycle.resource_limits()`), but the response carries only `hardware: { logical_cpus, cpu, cuda, metal }`:
- `logical_cpus` is already in `capabilities_response`;
- `cpu`/`cuda`/`metal` are `TargetAvailability` values. `cpu` and `metal` are constants (`verified_available`/`unknown`). `cuda` is read by `detect_local()` from a boot-time cache (OD-11): the probe runs at most once at daemon boot, only when GPU offload is configured, before identity is recorded; never on a request; in-process callers stay `unknown`. A layers>0 daemon without a preloaded model now records the loaded CUDA driver in its environment identity. The value discloses only whether a CUDA device was registered at boot, not memory or occupancy.

`unreserved_ram_bytes`, `unreserved_vram_bytes` and `cpu_architecture` are never emitted. A test pins the exact key set of `hardware`. Residual: `over_hardware_headroom` and `hardware_headroom_unknown` refusals are only reachable after `unqualified` and `unverified_custody`, which every daemon-built offer fails today. When an evidence registry makes them reachable, the occupancy disclosure must be re-reviewed (recorded under Not in scope).

**V2: task mismatch.** A loaded model whose served `paths` do not contain `(task, cpu)` is excluded before planning with reason `task_not_served`. The `task_mismatch` claim and test are dropped. Exclusion reasons are exactly `unknown_backend` (snapshot `backend: null`) and `task_not_served`.

**V3: tests added.**
- An unauthenticated *invalid* request (`max_estimated_total_ms: 0`) gets 401, not 400, and the connection closes. This proves auth runs before validation.
- With `require_auth = false`, the frame answers without a session.
- **Authority lock, exercised past evidence:** the trace's `trace_policy()` combined with *fully evidenced* synthetic offers (qualified, custody verified, all measurements, ready) and a synthetic compiled catalog. A resident offer yields `refuse: resident_reroute_not_authorized`; a cold offer with known headroom yields `refuse: cold_switch_not_authorized`. So even with evidence present, the trace's fixed policy can never propose an action.

**V4: every field is fixed.**

| `ModelOffer` field | Value |
|---|---|
| `model_id`, `backend` | from the snapshot entry (`backend` must be `Some`) |
| `task`, `target` | requested task, `Cpu` |
| `evidence_qualified` | `snapshot.qualified.contains(&ServingPath(task, Cpu))` (always false today) |
| `custody_verified`, `streaming_supported`, `serving_ready` | `false` |
| `quality_bps`, `p95_inference_ms`, `p95_cold_load_ms`, `resident_memory_bytes`, `working_memory_bytes` | `None` |
| `resident_handle` | `Some(handle_id)` from the snapshot |

| `SelectionPolicy` field | Value |
|---|---|
| `allowed_model_ids` | the request's list, else every offered id |
| `pinned_model_id`, `current_model_id` | `None` |
| `task`, `target`, `require_streaming` | request task, `Cpu`, request flag |
| `quality_floor_bps` | request value, else `0` |
| `max_model_memory_bytes` | request value, else `budget.max_total_memory`, else `u64::MAX` |
| `max_estimated_total_ms` | request value, else `u64::MAX` |
| `allow_resident_reroute`, `allow_cold_switch`, `allow_quality_escalation`, `cooldown_active` | `false` |
| `min_improvement_bps` | `0` |

**Zero values.** `validate()` rejects request values of 0 for both limits with 400. A configured budget whose `max_total_memory` is 0 passes through and the planner answers `refuse: invalid_policy`. A builder test covers this. An explicit empty allow-list also gives `invalid_policy`.

**V5: layering.**
- `models/selection_trace.rs` defines the models-layer input `SelectionTraceInput` (owned: task, preference, require_streaming, allowed ids, three optional limits). It also defines the Serialize-only, `#[non_exhaustive]` output `SelectionTrace<'s>`, which borrows model ids from the snapshot and holds the planner's `CandidateAssessment`s and `ModelAction`, and `pub(crate) fn trace_policy(...)`.
- `models` imports nothing from `ipc`. `ipc/handler_selection.rs` converts `SelectionTraceRequest → SelectionTraceInput` and serializes `SelectionTrace` with `serde_json::to_value`.
- `handshake_features()` lives in `ipc/handler_selection.rs` as `pub(super)`. It returns `[typed_inference_v1, selection_trace_v1]`.
- **Planner seam:** `pub(crate) fn plan_with_catalog_hardware_and_preference(offers, policy, compiled, hardware, preference)` in `model_selection_policy.rs`. It is `pub(crate)`, not public. The trace passes `snapshot.compiled`, so the catalog the planner judges against is the same one the snapshot reports. The existing public `plan_model_selection_with_local_limits_and_preference` is unchanged.

**V6: build path.**

| New file | Declared by |
|---|---|
| `src/models/selection_trace.rs` | `models/mod.rs`: `pub(crate) mod selection_trace;` |
| `src/models/selection_trace_tests.rs` | `selection_trace.rs`: `#[cfg(test)] #[path] mod tests;` |
| `src/ipc/protocol_selection_types.rs` | `ipc/mod.rs`: `pub mod protocol_selection_types;` plus `protocol.rs`: `pub use super::protocol_selection_types::*;` |
| `src/ipc/protocol_selection_tests.rs` | `protocol_selection_types.rs`: `#[cfg(test)] #[path] mod tests;` |
| `src/ipc/handler_selection.rs` | `ipc/mod.rs`: `mod handler_selection;` |
| `src/ipc/handler_classify_tests.rs` | `handler.rs`: `#[cfg(test)] #[path] mod classify_tests;` (moved, unchanged) |
| `src/ipc/server_selection_tests.rs` | `server_release_daemon.rs`: `#[path] mod selection_tests;` (as `capability_tests`) |
| `src/cli/models_select_cmd.rs` | `cli/mod.rs`: `pub mod models_select_cmd;`; called from `main.rs` |
| `src/cli/models_select_cmd_tests.rs` | `models_select_cmd.rs`: `#[cfg(test)] #[path] mod tests;` |
| `tests/selection_trace_contract_test.rs` | Cargo auto-discovered integration test (`public_contract_v1_test.rs` is already 254 lines, so it is not grown) |

**V7: Razor estimates.**

| File | Estimate |
|---|---|
| `selection_trace.rs` | ~170 lines |
| `selection_trace_tests.rs` | ~200 |
| `protocol_selection_types.rs` | ~90 |
| `protocol_selection_tests.rs` | ~80 |
| `handler_selection.rs` | ~50 |
| `server_selection_tests.rs` | ~170 |
| `models_select_cmd.rs` | ~190 |
| `models_select_cmd_tests.rs` | ~90 |
| contract test | ~50 |

All functions stay at 40 lines or fewer and nesting at 3 or fewer. Recorded over-cap files and their bounded growth:
- `handler.rs` (486): net negative. It gains the dispatch arm (~4 lines) and the features call, and the classify tests (~40 lines) move out.
- `protocol_types.rs` (361): +4 (two variants with attributes).
- `main.rs` (252): +2 (one `use` alias and one single-line dispatch arm). This is recorded rather than offset, because refactoring unrelated dispatch blind (no host compiler) adds risk.
- `protocol_compat.rs`: +4 (two lines in each list).
- `model_selection_policy.rs` (153): +~15.
- `model_selection_types.rs`: one derive.
- `cli_help.rs` (62): +~6. `cli_parser.rs` (237): one-line summary edit.

**V8: contracts.**
- `IPC_PROTOCOL_SCHEMA.md` gains a "Selection trace (additive in V1, authenticated; #50)" section: the frames, the feature, request fields and defaults, response keys, exclusion reasons, advisory semantics, and 401/400 behaviour.
- `tests/selection_trace_contract_test.rs` pins `{"type":"selection_trace_request","task":"text_generation"}` round-trip and defaults, the response tag, and rejection of an unknown field.
- `SelectionTraceRequest` and `SelectionTraceResponse` are `#[non_exhaustive]` with `new(task)` and `new(trace)` constructors, plus builder-style `with_preference`, `with_require_streaming` and `with_allowed` for the CLI.
- `cli_help.rs` documents `models select`; `cli_parser.rs` summary lists `select`.
- **Exit codes (unambiguous):**
  - 0: a trace was received, including a trace whose action is a refusal;
  - 1: an error frame, a protocol or authentication failure, or a daemon without `selection_trace_v1`;
  - 2: usage error;
  - 3: connection failure.

## Audit record
- **Revision 1: VETO** (8 violations: hardware disclosure, unreachable `task_mismatch` claim, test gaps, unspecified policy fields, layering, orphan wiring, Razor bookkeeping, contract docs). Report: `docs/archive/agent-staging/AUDIT_REPORT_SELECTION_TRACE.md`.
- **Revision 2: PASS with binding conditions R2-C1 to R2-C6.** The tribunal was an independent reviewer that read the code; nothing was compiled.

| Condition | How it is met |
|---|---|
| R2-C1 | `fixed_policy_refuses_even_fully_evidenced_offers_under_every_preference` runs a resident and a cold fully evidenced offer under all three preferences. It asserts the evidence checks pass (`refusal: None`), the action is `Refuse(_)`, and no `use_resident`/`propose_*` tag appears. |
| R2-C2 | `hardware_reports_only_disclosed_facts` pins the keys to `{cpu, cuda, logical_cpus, metal}` and `cuda`/`metal` to `"unknown"` (the unwarmed value; since OD-11 `cuda` can differ only on a GPU-configured daemon after its single boot-time probe). It feeds a known `unreserved_ram_bytes` and asserts that neither `unreserved_ram_bytes` nor `cpu_architecture` is serialized. |
| R2-C3 | Measured: `main.rs` 252→254 (+2); `protocol_types.rs` 361→365 (+4); `handler.rs` 486→448 (net −38). New files are all ≤250 lines (largest `selection_trace.rs` 250, `selection_trace_tests.rs` 243). Longest new function is 35 lines, and nesting is ≤3. |
| R2-C4 | `zero_configured_budget_with_a_real_offer_fails_closed` runs the planner on one offer. `no_models_and_no_allow_list_is_no_eligible_model` covers the shortcut separately. |
| R2-C5 | `plan_with_catalog_hardware_and_preference` is `pub(crate)` and documents that production passes the snapshot's in-crate catalog. The test-seam comment was corrected. |
| R2-C6 | Recorded under Not in scope and in `IPC_PROTOCOL_SCHEMA.md`. |

**Ledger:** no entry was written on this branch. The integrator appends the gate and implementation entries under the integration lease.

## Adaptive tiers (#50 gap 6, development branch)

Adaptive switching is off unless the operator sets `GG_CORE_ADAPTIVE_POLICY` to a policy file that sets `"enabled": true`. Nothing on IPC can enable, widen or feed it. An invalid policy fails `serve` at startup.

- **Policy** (`models/adaptive_policy.rs`, schema 1, unknown fields refused). It lists 2 to 8 CPU GGUF text-generation tiers, lowest first. Each tier has an `id`, a `models/*.gguf` path, a SHA-256 and an optional pinned artifact-set inventory (`artifact_manifest`). The policy also sets `dwell_ms`, `cooldown_ms`, `window_ms`, `max_switches_per_window`, `min_improvement_bps`, `quality_floor_bps`, `require_custody` (must be `true`), `pressure_queue_depth`, `idle_queue_depth`, `release_wait_ms` (at most 120000), `evaluate_every_ms` (at least 100), and the pinned `evidence_catalog` and `workload`. Every pinned input is read through the no-follow custody open with a byte bound and checked against its digest. At load, the daemon's own loader verifies each tier inventory, and its single weights entry must name exactly that tier's path and digest.
- **Optional memory gates** (#137, `models/adaptive_policy_memory.rs`). All three fields are optional and `schema_version` stays 1. A policy file without them behaves exactly as before: no memory reading is taken and no memory rule applies. A daemon that predates these fields refuses a file that carries them as invalid JSON (unknown fields), so add them only after every daemon reading the file has been upgraded.
  - `host_memory`: `{ "margin_bytes", "low_bytes", "low_hold_ms", "room_hold_ms" }`, all nonzero, `low_bytes < margin_bytes`, both hold times at least 5000 ms and at least `evaluate_every_ms`. It also requires `max_switches_per_window >= 2` and `window_ms >= room_hold_ms`. A step up needs available host memory of at least the target's measured `resident + working` bytes plus `margin_bytes`, and not below `low_bytes`, on every evaluation for `room_hold_ms` (at least two samples). Availability below `low_bytes` for `low_hold_ms` steps one tier down (trigger `host_memory_low`), before any queue signal, if the lower tier's measured footprint is strictly smaller; it still obeys dwell, cooldown, the window, the quality floor, `max_candidate_p95_ms` and the planner. An idle step up never takes the last switch slot of a window, so one stays available for a memory step down.
  - `vram`: `{ "margin_bytes", "measured_gpu_layers", "room_hold_ms" }` (all nonzero, `room_hold_ms` as above) plus a nonzero `vram_bytes` on **every** tier: the operator's measured per-process VRAM at `measured_gpu_layers`. `vram_bytes` without a `vram` block is refused. A step up needs device free memory (less the driver reserve) of at least `target.vram_bytes - current.vram_bytes + margin_bytes`. The gate, including its `room_hold_ms` settle time and the backoff below, is off when the daemon resolves zero GPU layers: a policy with only `vram` then steps up exactly as one without memory gates. It reads unknown (no step up) when the layer count cannot be resolved, differs from `measured_gpu_layers`, the device is busy, or there is not exactly one local offload device. The device is read only at the measured layer count, only on an evaluation that could decide an idle step up (idle matching queue, no other pending or in-flight work, past dwell and cooldown, target not backed off) and at most once per second; any other evaluation takes no device reading and restarts the settle time.
  - **Settle time**: when both gates apply, room must be sustained for the longer of the two `room_hold_ms` values.
  - **Backoff**: with either gate, a step up that ends in a rollback, and a completed memory step down, pause a step up to that tier for one `window_ms` (`memory_backoff`).
  - **Conservative by design**: the resident's bytes are not credited to the host reading, because its file-backed pages may already count as available. Evidence measured without offload overstates the host footprint of an offloaded tier, so the host gate can hold a step up that would have fitted.
  - **Limit**: a switch still needs the scheduler barrier and zero in-flight work. Under continuous work on the resident tier a memory step down does not fire; it is not deferred, and it is dropped as soon as host memory recovers.
  - **Not enforcement**: the gates are advisory readings taken before a switch. Nothing stops a load from paging the host, GG-CORE takes no action on any other process, and an unknown reading holds every step up but never blocks a step down. Host and device memory are read on Windows only for now; elsewhere an enabled gate reads unknown, so it never steps up. A warning is logged once at start for unreadable host memory or a layer count other than the measured one, and once at the first unreadable device reading.
- **Signal**: the scheduler's matching queue depth, the optional age of its oldest request (`pressure_queue_wait_ms`), other pending and in-flight work, and, with the optional memory gates, host and device memory readings. Depth at or above `pressure_queue_depth`, or a queued request older than `pressure_queue_wait_ms`, steps one tier down; depth at or below `idle_queue_depth` with no other pending or in-flight work steps one tier up. A sustained host memory shortage steps down before any queue signal. Inference latency telemetry is not used.
- **Controller** (`models/adaptive_controller.rs`): a pure function. It holds for dwell, cooldown, the per-window attempt budget, missing custody, missing evidence, no quality gain (step up) or too little p95 gain (step down). Otherwise the existing planner is the eligibility gate (qualification, custody, compiled path, quality floor, memory and headroom).
- **Evidence** (`models/selection_live_evidence.rs`): a record applies only when the bound artifact set and this daemon's boot-time `runtime_sha256` and `environment_sha256` all match its key.
- **Execution** (`models/adaptive_executor.rs`): only `spawn_cold_switch` with `ColdSwitchRequest::operator` (operator authority, drain before unload). The target's pinned digest is enforced before any backend reads it (`expected_to_sha256`), and a failure rolls back to the verified source. Attempts are logged on target `gg_core::adaptive` with `reason="adaptive"`. The IPC switch journal is keyed by client operation IDs and has no reason field, so adaptive switches are not journaled there.
- **Not implemented**: an IPC adaptive status (`handler.rs` is over the size cap), and latency or task-class signals.
- **Tests**:
  - Model-free: `adaptive_policy_tests.rs`, `adaptive_controller_tests.rs` and `adaptive_executor_tests.rs` (fake preparer).
  - Real model, feature `gguf`: `adaptive_real_tests.rs`. It runs only when `GG_ADAPTIVE_BASE`, `GG_ADAPTIVE_LOW` and `GG_ADAPTIVE_HIGH` are set, and prints `ADAPTIVE` lines.
