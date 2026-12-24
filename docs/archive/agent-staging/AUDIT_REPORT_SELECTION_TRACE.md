# AUDIT REPORT

**Tribunal Date**: 2026-12-02
**Target**: GG-CORE runtime-emitted model selection trace (#50), plan `docs/integration/V1_SELECTION_TRACE_PLAN.md` (Revision 1, base `bda1804`)
**Risk Grade**: L3
**Auditor**: The QoreLogic Judge

---

## VERDICT: VETO

---

### Executive Summary

The core trust design holds up against the code. Offers come only from the daemon's `CapabilitySnapshot`. `evidence_qualified` is always false today because `qualified` is `Vec::new()` (`capability_snapshot.rs:115`), and `custody_verified` is hardcoded false. The plan also fixes `allow_resident_reroute`, `allow_cold_switch` and `allow_quality_escalation` to false, with `current_model_id` and `pinned_model_id` set to `None`. With those inputs `action_for` (`model_selection_decide.rs:189-220`) cannot return `UseResident`, `ProposeResidentReroute` or `ProposeColdSwitch`. `cooldown_active = false` cannot create authority either. No crate is added and no forbidden module is introduced.

The plan still fails the tribunal, for these reasons:
- **Disclosure:** the trace discloses live memory occupancy that `capabilities_response` does not, and the plan never mentions it.
- **False claim:** it says the planner reports `task_mismatch`, which the planner's check order makes impossible for daemon-built offers. The test planned for it cannot be written.
- **Tests:** the planned tests do not show that authentication runs before validation, and they never exercise the fixed-false authority policy.
- **Underspecified seams:** `min_improvement_bps`, `resident_handle`, the type of `request_view`, where `handshake_features()` lives, and the seam's visibility are all left open. One of these could reverse the models→ipc layering.
- **Module wiring:** the plan names no `mod` declaration for its new files and no file for any of its tests.
- **Razor:** it grows `main.rs`, which is already over the cap, without recording it.
- **#112 contract:** the protocol schema, the public contract test and the CLI help text are not updated.

### Audit Results

#### Security Pass

**Result**: FAIL

Verified as safe:
- **Auth placement:** the plan puts `require_auth` before validation and work. An unauthenticated frame on the default path gets `Err(NotAuthenticated)`, which the server turns into 401 and then a close (`server.rs:250-265`).
- **Evidence cannot be forged:** `deny_unknown_fields` already works inside the internally tagged `IpcMessage` (`protocol_typed.rs:92`), so a forged `offers` or `evidence` field fails decode with 400 and the connection stays open (`server.rs:89-107`).
- **Response not ingested:** a client-sent `selection_trace_response` reaches the default 400 arm (`handler.rs:274-280`).
- **No load amplification:** the cost matches `capabilities_request`: one engine read lock, one handle lookup per model, and a pure planner over at most N loaded models. The allow-list (64 × 256 B) is also capped by the frame size. Nothing is mutated: the snapshot, `HardwareProfile::detect_with_limits` and the planner only read.

Findings:
- **Undeclared new disclosure (V1).** The trace emits `hardware`, the `HardwareProfile` from `detect_with_limits` (`hardware_profile.rs:70-79`):
  - `unreserved_ram_bytes` = `max_total_memory − current_memory`. `current_memory` counts every in-flight working reservation, not only resident weights.
  - `cpu_architecture` is also new.

  `capabilities_response` exposes only `logical_cpus`, `accelerators: null` and the static `budget` (`capability_snapshot.rs:180-199`). No IPC metrics gauge is set in production (only `MetricsStore::set_gauge` exists, and nothing calls it). The unauthenticated `models_request` exposes only static model sizes. The trace would therefore be the first IPC surface to expose live occupancy: a pollable signal of other callers' in-flight request activity. The plan has no disclosure analysis, unlike Revision 2 of the capability plan ("Disclosure (finding 8)").
- **Planned tests do not prove the security claims (V3):**
  - The only unauthenticated test sends a *valid* request. Nothing shows that an unauthenticated *invalid* request (for example `quality_floor_bps: 20000`) gets 401 and a close, not 400. That ordering is what proves "auth before any work".
  - The "never contains `use_resident`…" builder test passes trivially, because every offer refuses at `Unqualified` (`model_selection_assess.rs:66-68`) before `action_for` runs. The fixed-false authority policy, the plan's second line of defence ("a trace can never be replayed as authority"), is never exercised.

#### Ghost UI Pass

**Result**: PASS

Each CLI flag maps to a real request field that is passed into the real planner: `--task`, `--prefer-degraded`, `--require-streaming`, `--allow` and `--json`. While no evidence exists, `--prefer-degraded` and `--require-streaming` cannot change the action; the plan states that openly as the intended output. No placeholder path was found.

#### Section 4 Razor Pass

**Result**: FAIL

| Check | Limit | Blueprint Proposes | Status |
| --- | --- | --- | --- |
| Max function lines | 40 | Not estimated. Argument parsing (5 flags) and JSON assembly are plausible at ≤40 if split. | OK (unproven) |
| Max file lines | 250 | `main.rs` is 252 now and gains a dispatch arm. The new files have no estimates. `selection_trace.rs` holds the builder plus about 9 builder tests with no separate test file named. | FAIL |
| Max nesting depth | 3 | Not estimated | OK (unproven) |
| Nested ternaries | 0 | 0 | OK |

- `handler.rs`: the net-shrink claim is correct. Moving `classify_tests` (lines 441-486, 46 lines) out leaves about −38 lines after the dispatch arm.
- `protocol_types.rs` (361): grows only by the variant lines, as the capability plan's P5 precedent allows.
- `main.rs` (252, over cap): the plan says it "gains one dispatch arm" but never records it as an existing violation. It offers no offset and shows no zero-growth routing (V7). The capability plan's precedent allowed growth only for violations it recorded.

#### Dependency Pass

**Result**: PASS

| Package | Justification | <10 Lines Vanilla? | Verdict |
| --- | --- | --- | --- |
| (none new) | `serde` and `serde_json` are already in use | n/a | PASS |

No `reqwest`, `hyper`, WebSocket or traversal crate is added.

#### Orphan Pass

**Result**: FAIL (V6)

| Proposed File | Entry Point Connection | Status |
| --- | --- | --- |
| `ipc/protocol_selection_types.rs` | No `pub mod` named in `ipc/mod.rs`. It must be `pub`, because `cli/` and external crates use it. | ORPHAN (undeclared) |
| `ipc/handler_selection.rs` | No `mod` named in `ipc/mod.rs` (precedent: `mod handler_capabilities;`) | ORPHAN (undeclared) |
| `ipc/handler_classify_tests.rs` | Implied `#[cfg(test)] #[path]` in `handler.rs` | Connected (implied) |
| `models/selection_trace.rs` | No `mod` named in `models/mod.rs`; visibility unstated | ORPHAN (undeclared) |
| `cli/models_select_cmd.rs` | No `pub mod` named in `cli/mod.rs`. It must be `pub` for `main.rs` (a separate bin) to reach it. | ORPHAN (undeclared) |
| Builder, wire, IPC and CLI tests | No file is named. IPC tests must be declared from `server_release_daemon.rs`, as `capability_tests` is (P5 precedent). | ORPHAN (no home) |

#### Macro-Level Architecture Pass

**Result**: FAIL (V5)

- **Undefined argument type:** `selection_trace(snapshot, hardware, request_view)` never defines `request_view`. Today `models/` has zero `crate::ipc` imports. If the builder takes `SelectionTraceRequest` (an ipc type), the domain layer would import the transport layer, reversing the direction.
- **Output type unnamed:** the builder returns `serde_json::Value` directly. The plan says the trace comes from "serializing Serialize-only types" but never names the type, so no models-layer output struct is defined. The capability pattern keeps a typed `CapabilitySnapshot` in models and serializes in the ipc sidecar.
- **Undefined homes:** the location of `handshake_features()` and the visibility of `plan_model_selection_with_hardware_and_preference` are not given. The prompt calls the seam "private"; the plan does not say so.
- **Delegation is sound:** `…_with_local_limits_and_preference` would delegate to the new seam, so its current behaviour is preserved (`model_selection_policy.rs:78-87`).

### Violations Found

| ID | Category | Location | Description |
| --- | --- | --- | --- |
| V1 | Security (L3), disclosure | Plan §Design 2 "Output … `hardware` (the `HardwareProfile` used)"; `hardware_profile.rs:70-79` | The trace emits `unreserved_ram_bytes` (live `max_total − current_memory`, which includes other callers' in-flight working reservations) and `cpu_architecture`. Neither is in `capabilities_response`. This is a new live-occupancy side channel with no disclosure analysis, no redaction and no test. |
| V2 | Hallucination / unimplementable test | Plan §Design 2 ("so the planner reports `task_mismatch`"); §Tests "the task-mismatch path"; `model_selection_assess.rs:60-74` | The planner checks `NotAllowed`, `NotPinned`, `Unqualified`, `UnverifiedCustody` and only then `TaskMismatch`. `custody_verified` is hardcoded false, so daemon-built offers can never yield `task_mismatch`, even if `qualified` is populated later. The claim is false, the listed test cannot pass as described, and a model that does not serve the task is reported as `unqualified`. |
| V3 | Security test sufficiency | Plan §Tests (IPC, Builder) | (a) There is no test that an unauthenticated **invalid** request gets 401 and a close, not 400, so "auth before validate/work" is unproven. (b) The no-authority assertion passes trivially: every offer refuses at `Unqualified`, so the fixed-false policy (`allow_*`, `current_model_id`, `pinned_model_id`) is never exercised. |
| V4 | Policy specification incomplete | Plan §Trust model, §Design 2; `model_selection_types.rs:9-31,52-74`; `model_selection_decide.rs:97-108` | `min_improvement_bps` (InvalidPolicy if >10000) and `ModelOffer.resident_handle` (which decides `NotReady` versus the cold path and the action variant) are unspecified. The default `max_model_memory_bytes = budget.max_total_memory` turns a zero budget into `invalid_policy`, which would be reported as a host-policy error, and this case is not covered. "Defaults grant nothing" is asserted without the full field set. |
| V5 | Macro architecture / layering | Plan §Design 2–4 | The type of `request_view` is undefined, which risks a models→ipc import (none exists today). The Serialize-only trace output type is unnamed (the builder returns `Value` from `models`). The location of `handshake_features()` and the seam's visibility are unspecified. |
| V6 | Orphan | Plan §Design 1–5, §Tests | No `mod` or `pub mod` declarations in `ipc/mod.rs`, `models/mod.rs` or `cli/mod.rs` for 4 new files, and no file named for builder, wire, IPC or CLI tests. IPC tests must be declared from `server_release_daemon.rs`. |
| V7 | Razor | Plan §Razor; `core-runtime/src/main.rs` (252 lines) | The plan grows an already over-cap file and does not record the existing violations (`main.rs` 252, `protocol_types.rs` 361, `handler.rs` 486). It gives no line estimates for the new files. The builder plus about 9 tests in `selection_trace.rs` has no stated split. |
| V8 | #112 compatibility / contract docs | Plan §Compatibility; `docs/IPC_PROTOCOL_SCHEMA.md:281-293`; `core-runtime/tests/public_contract_v1_test.rs:67`; `cli_help.rs:8-47`; `cli_parser.rs:22` | Four gaps: (a) no schema documentation for `selection_trace_request` or `selection_trace_response`, the feature string, `trace.schema_version` versus the IPC version, or the 400/401 semantics, as the capability precedent C7 has; (b) no stable wire-tag test in `public_contract_v1_test.rs`, as `additive_capability_frames_have_stable_wire_tags` has; (c) `#[non_exhaustive]` plus constructors are not specified for the new public wire structs, so a later optional field would break Rust constructors; (d) `models select` and its exit codes are missing from the help text. The exit-code wording also conflicts: "0 trace received (whatever the action)" versus "1 refusal". |

### Required Remediation (if VETO)

1. **V1:** Do one of the following. (a) Emit in the trace only the hardware facts `capabilities_response` already discloses: `schema_version`, `available_cpu_threads` and per-target availability, redacting `unreserved_ram_bytes` and `cpu_architecture` to `null`. Or (b) add a "Disclosure" section that justifies live headroom to authenticated callers under the shared-token model. Then document the field in `IPC_PROTOCOL_SCHEMA.md` and add a test that asserts exactly which `hardware` keys are emitted.
2. **V2:** Do one of the following. (a) Exclude task-mismatched models before planning, with an explicit reason (for example `task_not_served`, listed with `unknown_backend` and `no_served_path`), and test that. Or (b) delete the `task_mismatch` claim and test, and state that the planner reports the first failing check (`unqualified` until evidence exists).
3. **V3:** Add these IPC tests:
   - an unauthenticated request that also fails `validate()` → `error{code:401}`, then the connection closes;
   - a `require_auth = false` handler answers without a session (capability precedent C2).

   Add a builder- or planner-level test that applies the trace's exact fixed policy to fully evidenced synthetic offers, through the private seam or a returned policy view. It must show that only `Refuse(ResidentRerouteNotAuthorized | ColdSwitchNotAuthorized | …)` can result, never `use_resident`, `propose_resident_reroute` or `propose_cold_switch`.
4. **V4:** List every `SelectionPolicy` and `ModelOffer` field with its exact value, including `min_improvement_bps` (for example `0`) and `resident_handle` (for example `Some(handle_id)` from the snapshot, or `None`, with the reason). Define the zero-budget case: either exclude it before planning with an explicit reason, or fall back to `u64::MAX` with that stated. Add a builder test for it.
5. **V5:**
   - Define the builder input as a models-layer type (for example `SelectionTraceInput<'a>` in `models/selection_trace.rs`), converted from the wire request in `ipc/handler_selection.rs`.
   - Name a Serialize-only, `#[non_exhaustive]` `SelectionTrace` output struct in models, and serialize it in the ipc sidecar.
   - Say where `handshake_features()` lives.
   - Make the planner seam `pub(crate)`, or justify a `pub` addition.
6. **V6:**
   - List each declaration: `pub mod protocol_selection_types;` and `mod handler_selection;` in `ipc/mod.rs`, the visibility of `selection_trace` in `models/mod.rs`, and `pub mod models_select_cmd;` in `cli/mod.rs`.
   - Name every test file and where it is declared: `selection_trace_tests.rs`, wire tests, `server_selection_tests.rs` declared from `server_release_daemon.rs`, and CLI tests.
7. **V7:** Give line estimates for each new file. Either offset the `main.rs` growth (for example move `run_unload_cmd` or `run_config_cmd` into `cli/`) so net growth is ≤ 0, or record `main.rs` (252), `protocol_types.rs` (361) and `handler.rs` (486) as existing violations with bounded growth, as the capability plan's P5 did.
8. **V8:**
   - Add the `IPC_PROTOCOL_SCHEMA.md` section.
   - Add a `public_contract_v1_test.rs` wire-tag test for both frames and the request defaults.
   - Specify `#[non_exhaustive]` plus `new()` for `SelectionTraceRequest` and `SelectionTraceResponse`.
   - Update `cli_help.rs` MODELS_HELP and the `cli_parser.rs` summary with `models select` and its exit codes.
   - Make the exit-code wording unambiguous: "1 = daemon error frame, protocol or auth failure; a trace whose action is `refuse` exits 0".

### Shadow Genome text (for the integrator to append; NOT written by the Judge)

```markdown
---

## Failure Entry #6

**Date**: 2026-12-02
**Verdict ID**: V1_SELECTION_TRACE_AUDIT (VETO, revision 1)
**Failure Mode**: HALLUCINATION + SECURITY_STUB (undeclared disclosure) + ORPHAN + COMPLEXITY_VIOLATION

### What Failed
The authenticated `selection_trace_request` / `selection_trace_response` plan (#50) in docs/integration/V1_SELECTION_TRACE_PLAN.md.

### Why It Failed
- The trace re-emitted an internal `HardwareProfile` wholesale. This added live `unreserved_ram_bytes` (budget minus current reservations, a cross-session occupancy signal) and `cpu_architecture`, beyond what `capabilities_response` discloses, with no disclosure analysis.
- It claimed that the planner reports `task_mismatch` for daemon-built offers. The planner checks `Unqualified` and `UnverifiedCustody` first, and custody is hardcoded false, so the claim and its test were impossible.
- The no-authority test passed trivially: the evidence gate refused everything first, so the fixed-false authority policy was never exercised. No test proved that auth precedes validation.
- Several things were left unspecified: some policy and offer fields (`min_improvement_bps`, `resident_handle`), the builder's input type (a possible models→ipc import), module declarations and test homes.
- It grew the over-cap `main.rs` without recording it, and omitted #112 contract artifacts: schema documentation, the public wire-tag test and the `#[non_exhaustive]` constructors.

### Pattern to Avoid
- Never serialize an internal evidence or profile struct into an IPC response without diffing its fields against what is already disclosed.
- Before claiming which refusal reason a fail-closed checker reports, trace its check order.
- When the first gate makes a defence-in-depth layer unreachable, test that layer directly.
- An L3 plan must give the exact value of every policy field, the layer that owns each type, every `mod` declaration and every test file.

### Remediation Attempted
Pending: the Governor revises the plan (Revision 2) against V1–V8.
```

### Verdict Hash

```
SHA256(this_report, with this line's digest field replaced by "<pending>") = 2f2d7487998247abfbbc3571c16ce88b78eb00e8398b66e08f920d8d5edbd5ed
```

---

_This verdict is binding. Implementation may NOT proceed without modification._

---

## Revision 2 tribunal

**Tribunal Date**: 2026-12-02
**Target**: `docs/integration/V1_SELECTION_TRACE_PLAN.md`, section "Revision 2: remediation of audit VETO (V1–V8)", which governs where it differs from Revision 1
**Risk Grade**: L3
**Auditor**: The QoreLogic Judge

### VERDICT: PASS (with binding conditions R2-C1 to R2-C6)

Each remediation claim was checked against the code at `bda1804`. Nothing was compiled; host cargo is blocked. No remaining violation blocks implementation. The conditions below bind implementation and substantiation (`/ql-substantiate`).

### Remediation verification

| Finding | Revision 2 claim | Verified against code | Result |
|---|---|---|---|
| V1 | `hardware` carries only `{logical_cpus, cpu, cuda, metal}`. The headroom fields and `cpu_architecture` are never emitted. | `HardwareProfile::detect_local()` (`hardware_profile.rs:47-58`) sets `cpu: VerifiedAvailable`, `cuda: Unknown` and `metal: Unknown` from constants. `detect_with_limits` changes only `unreserved_ram_bytes` (`:70-79`). `logical_cpus` is already disclosed (`capability_snapshot.rs:180-186`). The other trace keys (`excluded`, `assessments`, `action`) carry no budget or occupancy value. A headroom refusal is reachable only after `Unqualified` and `UnverifiedCustody` (`model_selection_assess.rs:15-24,66-71`), and every daemon-built offer fails those because `custody_verified = false`. | Resolved |
| V2 | Models not serving the task are excluded as `task_not_served`. The `task_mismatch` claim is dropped. | The offer task always equals the policy task, so `TaskMismatch` is unreachable by construction. `paths` is the compiled-reachable intersection for the detected backend (`capability_snapshot.rs:131-139`), so a known-backend model with no compiled path for the task is also excluded. | Resolved |
| V3 | Tests: unauthenticated *invalid* request gets 401 and a close; a `require_auth=false` case; the authority lock exercised past evidence. | **Auth ordering:** a decodable request with `max_estimated_total_ms: 0` takes the default path. `require_auth` returns `Err(NotAuthenticated)`, and the server answers 401 and breaks (`server.rs:250-265`) before `validate()`.<br>**Authority lock, resident offer** (fully evidenced, `serving_ready`, `Some(handle)`, unknown or adequate headroom): `assess` returns `Ok` (`assess.rs:34-51,132-134`). `incumbent` is `None` because `current_model_id` is `None` (`decide.rs:42-45`). `authorized_choices` drops it because `allow_resident_reroute` is false (`shortlist.rs:23-25`); escalation approval is not needed with `current = None` (`decide.rs:247-249`). `normal_ranked = viable` (`decide.rs:60-64`); `stabilize` with no incumbent returns `preferred` (`decide.rs:164-166`). `action_for` skips `UseResident` (`current` is `None`) and the cooldown branch (false), and returns `Refuse(ResidentRerouteNotAuthorized)` (`decide.rs:195-213`).<br>**Authority lock, cold offer** (known, sufficient headroom): the same path ends in `Refuse(ColdSwitchNotAuthorized)` (`decide.rs:218`).<br>**General case:** `action_for` can return `Use*` or `Propose*` only when `current_model_id == Some` or an `allow_*` flag is true. Neither holds under `trace_policy()`, so the claim holds for every preference. `RequireReadyResident` with no permitted residents yields `Refuse(ResidentRequiredByHost)` (`decide.rs:54-59`). | Resolved (R2-C1 widens the test) |
| V4 | Every `ModelOffer` and `SelectionPolicy` field has a fixed value. `min_improvement_bps = 0`; `resident_handle = Some(handle_id)`; zero-budget handling stated. | The values pass `invalid_policy_or_catalog` (`decide.rs:97-108`). Quality floor 0 ≤ 10000; `min_improvement_bps` 0; memory ceiling `budget` or `u64::MAX`; latency ceiling `u64::MAX` (nonzero); pin `None`. `validate()` rejects zero limits and empty ids. A configured `max_total_memory = 0` reaches the planner (once offers exist) and gives `InvalidPolicy`, which is fail-closed and tested. The no-offers shortcut runs before the planner, so the zero-budget test must include an offer (R2-C4). Fixed fields cannot weaken a check, because every flag only removes authority. | Resolved |
| V5 | Models-layer `SelectionTraceInput`; Serialize-only `#[non_exhaustive]` `SelectionTrace<'s>`; `pub(crate)` seam taking `snapshot.compiled`; `handshake_features()` is `pub(super)` in `handler_selection.rs`. | `models/` has zero `crate::ipc` imports today, and the plan keeps that. The wire types import `InferenceTask` and `DegradedModelPreference` from models (ipc → models, the correct direction); `InferenceTask` already derives `Deserialize` (`backend_capabilities.rs:21-28`). A `pub(crate)` fn in `pub mod model_selection_policy` is reachable from sibling `models::selection_trace`. `snapshot.compiled` is `compiled_backend_capabilities()` (`capability_snapshot.rs:91,112`), a `Serialize`-only type built only in-crate, so no external caller can supply a catalog. `pub(super)` in `ipc::handler_selection` is visible to the sibling `ipc::handler`. The public `…_with_local_limits_and_preference` is unchanged. | Resolved (R2-C5: doc accuracy) |
| V6 | Each new file has a declaration, and the contract test is auto-discovered. | `core-runtime/Cargo.toml` has no `autotests = false` and no `[[test]]` table, so `tests/*.rs` is auto-discovered. `protocol.rs` already glob re-exports the sibling payload modules (`protocol.rs:7-12`), so adding `protocol_selection_types::*` follows the pattern. `cli/mod.rs` uses `pub mod` for commands that `main.rs` reaches (`cli/mod.rs:18-30`). Declaring `selection_tests` from `server_release_daemon.rs` mirrors `capability_tests` (`server_release_daemon.rs:94-95`). `public_contract_v1_test.rs` is 254 lines, so a separate contract file is justified. | Resolved |
| V7 | Line estimates; over-cap files recorded with bounded growth. | All estimates are under 250 (largest: `selection_trace_tests.rs` ~200, `models_select_cmd.rs` ~190). Recorded growth: `main.rs` 252 → about 254 (+2), `protocol_types.rs` 361 → +4, `handler.rs` 486 → net negative (`classify_tests` is 46 lines). This matches the capability plan's P5 precedent (recorded, bounded). | Resolved (R2-C3 binds the bounds) |
| V8 | Schema section, contract test, `#[non_exhaustive]` constructors, help text, unambiguous exit codes. | All present in the plan. This matches the `CapabilitiesResponse::new` pattern (`protocol_capability_types.rs:13-23`) and `additive_capability_frames_have_stable_wire_tags`. The handshake `features` gains one string; existing consumers check membership (`typed_cmd.rs:39-49`; `tests/typed_ipc_test.rs:108`), and no test asserts exact equality. | Resolved |

### Six-pass result (Revision 2)

| Pass | Result | Note |
|---|---|---|
| Security | PASS | Auth runs before validation and work. Forged evidence cannot be decoded. Responses are never ingested. No new live disclosure. The authority lock is shown past the evidence gate. No mutation. Cost matches `capabilities_request`. |
| Ghost UI | PASS | Every flag maps to a field read by the planner. |
| Section 4 Razor | PASS | New files are within limits by estimate. Over-cap files are recorded with bounded growth (R2-C3). |
| Dependency | PASS | No new crates. |
| Orphan | PASS | Every file has a declaration. Cargo auto-discovers the integration test. |
| Macro architecture | PASS | Layering runs models ← ipc ← cli. The snapshot is the single catalog source. Planner logic is not duplicated. |

### Violations Found (Revision 2)

| ID | Category | Location | Description |
|---|---|---|---|
| (none blocking) | | | |

### Binding conditions

| ID | Condition |
|---|---|
| R2-C1 | Run the authority-lock test (fully evidenced synthetic offers with `trace_policy()`) under all three `DegradedModelPreference` values. Assert that the action is always `Refuse(_)` and that the serialized trace contains none of `use_resident`, `propose_resident_reroute`, `propose_cold_switch`. |
| R2-C2 | The `hardware` key-set test asserts exactly `{logical_cpus, cpu, cuda, metal}`, with `cuda` and `metal` equal to `"unknown"`. A second assertion checks that the serialized trace contains neither `unreserved_ram_bytes` nor `cpu_architecture`. |
| R2-C3 | Substantiation checks the recorded bounds: `main.rs` ≤ +2 lines, `protocol_types.rs` ≤ +4, `handler.rs` net negative, and every new file ≤ 250 lines, functions ≤ 40, nesting ≤ 3. Any excess is a substantiation failure. |
| R2-C4 | The zero-budget builder test includes at least one known-backend, task-serving offer, so the planner runs and answers `invalid_policy`; the no-offers shortcut must not be what it tests. A separate test covers no offers with no allow-list giving `no_eligible_model`. |
| R2-C5 | The new `pub(crate)` seam documents that production passes the snapshot's own `compiled_backend_capabilities()`. The stale comment on `plan_with_compiled_catalog` ("production always uses its own compiled catalog", `model_selection_policy.rs:89`) is corrected or left true. The seam is not made `pub`. |
| R2-C6 | The residual occupancy-disclosure re-review trigger is actually recorded. Revision 2 says it is "recorded under Not in scope", but that section (plan lines 53-56) was not updated. Add it there and in the `IPC_PROTOCOL_SCHEMA.md` selection-trace section. |

### Verdict Hash (Revision 2)

```
SHA256(this_report, with this line's digest field replaced by "<pending-r2>") = 02c8c92a6c2e5bf5c46720cb0c101d478c270274895a79c52d79d43cd0f0e280
```

The Revision 1 hash line above is kept as the historical record of the Revision 1 verdict.

---

_This verdict is binding. Implementation may proceed subject to R2-C1 to R2-C6._
