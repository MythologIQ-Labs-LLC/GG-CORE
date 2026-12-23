# Memory-aware adaptive switching: plan (#137, #50)

**Status:** rev 3, audited. Rev 1: VETO (six blocking findings). Rev 2: PASS WITH CONDITIONS from a second, separate reviewer. Rev 3 is rev 2 plus those conditions, which are binding and override the Design text where they differ (section "Audit conditions"). Both reviews were agent reviews, not an independent organisational sign-off (AGENT_PRINCIPAL_NOT_ESTABLISHED).
**Risk:** L2. Runtime decision logic and additive fields on the existing authenticated `adaptive-status` response. No new IPC frame, no new authority, no change to load, custody, drain or rollback.
**Base:** `int/convergence-wave1` at `896bd39e`.
**Scope authority:** owner decision 2026-12-23, "Add memory-aware switching to v1" (OD-18).

## Problem
The adaptive controller steps a tier up when the queue is idle and down under queue pressure (`adaptive_controller.rs` `direction`). Its only memory input is admission accounting: `switch_headroom` reports `max_total_memory - current_memory` plus the resident's charged bytes. It never reads how much physical RAM the host has available, and `unreserved_vram_bytes` is always `None`. On a shared desktop the daemon can step up into memory another program has just taken, and it keeps a large tier while the host runs short.

Observed on the qualification host, 2026-12-23: 11 GiB available of 63 GiB when a 37 GiB model was about to load; per-process VRAM of 925 MiB (qwen2.5-0.5b) and 1527 MiB (qwen2.5-1.5b) at 99 layers, flat over 10 round trips; 221 MiB held with no resident model.

## Goal
1. A step up happens only when the host has had room for the target, in RAM and (when layers are offloaded) in VRAM, for a sustained period.
2. Sustained host memory shortage steps one tier down.
3. Every memory hold and every switch's trigger is visible in `models adaptive-status`.

## Non-goals
- No action on any other process; no cache flushing or trimming. GG-CORE reports; the embedding application decides.
- No change to the CPU-keyed evidence lookup, the evidence catalogue schema or the planner's `target` (open item on #137).
- No partial-offload fitting, context shrinking, plain-load preflight report or investigation of the 221 MiB residue (Later).
- Not enforcement. Nothing in GG-CORE stops a load from paging the host: the budget, the Job Object cap and rollback bound GG-CORE's own commit, not host availability, and an oversubscribed GPU load on Windows can spill to shared memory instead of failing. These gates are advisory readings taken before a switch; the hysteresis in step 7 exists because they can be wrong.

## Design
1. **Readings seam** (new `models/adaptive_readings.rs`): `trait MemoryReadings { fn host_available(&self) -> Option<u64>; fn device_free(&self) -> Option<u64>; }`, held as `Arc<dyn MemoryReadings + Send + Sync>` on `AdaptiveContext`. The production implementation calls steps 2 and 3; tests inject a fake that also counts calls.
2. **Host RAM** (`memory/host.rs`): `available_physical_bytes() -> Option<u64>`. Windows `MEMORYSTATUSEX.ullAvailPhys`; Linux `MemAvailable` from `/proc/meminfo` (`None` if unreadable, including under the syscall filter); elsewhere `None`. Never cached.
3. **Device free memory**:
   - `engine/gpu_admission.rs` (built in every configuration): `pub(crate) fn device_headroom() -> Option<u64>`; without the `gguf` feature it returns `None`.
   - `engine/gguf/offload_devices.rs`: new `pub(in crate::engine::gguf) fn single_device_memory() -> Result<Option<(usize, usize)>, InferenceError>`: a raw `(free, total)` of the one registered offload device, `None` for zero or several devices; it does not go through `DeviceBinding::capture()` (which errors on exhausted capacity and would turn "short" into "unknown"). Re-exported through `offload.rs`/`gguf/mod.rs` for `gpu_admission`.
   - `device_headroom` obtains the process backend first, as `accelerator_observation.rs` does, takes `GPU_ALLOCATION_GATE` with **`try_lock`** (busy → `None`), and returns `free - device_reserve(total)` (saturating); inconsistent readings (`total == 0`, `free > total`) → `None`. Called via `spawn_blocking`.
   - It is read **only** when the VRAM gate is enabled and the resolved layer count is above zero. A CPU daemon never touches the native device registry. This amends the "probe never runs after boot" rule in `accelerator_availability.rs`: the module doc gains "except the adaptive VRAM gate, when the operator enabled it and offload is configured".
4. **Layer count** (`models/adaptive_runtime.rs`): resolved once at controller start through `config::load_gguf_config()`, the function the load path uses, and stored on `AdaptiveContext` as `gpu_layers: Option<u32>`; a resolver error is `None`, which holds every VRAM-gated upshift.
5. **Policy fields** (`AdaptiveSelectionPolicy`, optional, `schema_version` stays 1; an existing file parses unchanged and takes none of the new paths; a file with the new fields is refused as invalid JSON by an older daemon, which the operator contract states). Parsing and validation go in a new sidecar `models/adaptive_policy_memory.rs`:
   - `host_memory`: `{ margin_bytes, low_bytes, low_hold_ms, room_hold_ms }`. `low_bytes < margin_bytes`; both hold times ≥ 5000 ms and ≥ `evaluate_every_ms`; all nonzero.
   - `vram`: `{ margin_bytes, measured_gpu_layers, room_hold_ms }` plus `vram_bytes` on **every** tier (the operator's measured per-process VRAM at `measured_gpu_layers`). Missing on any tier, or zero, is refused. At controller start a `measured_gpu_layers` different from the resolved layer count is logged once and the VRAM gate reads unknown.
6. **Trigger** (new enum `SwitchTrigger { QueueIdle, QueuePressure, HostMemoryLow }`): returned by `direction` with the target, carried on `Decision::Switch`, `StepOutcome::Attempted` and `LastSwitch`. It is a new status field `last_switch_trigger`; `last_switch_cause` (the rollback failure code) is unchanged.
7. **Controller rules** (new sidecar `models/adaptive_memory_gate.rs`, pure; `direction` and `plan_target` call into it):
   - Inputs added to `AdaptiveSignals`/`PlanningFacts`: `host_available`, `device_free`, `gpu_layers`, and from executor state `low_since: Option<Instant>`, `room_since: Option<Instant>`, `memory_backoff: Option<(usize, Instant)>`.
   - **Precedence.** Evaluated before queue signals: if `host_memory` is set, `low_since` is older than `low_hold_ms` and the resident is above the bottom tier → target `current - 1`, trigger `HostMemoryLow`, regardless of `other_pending`/`active_work`. At the bottom tier → `Hold::AtBottomTier`.
   - **Step-up gate.** For a `QueueIdle` step up:
     - RAM (when `host_memory` set): hold `HostMemoryUnknown` if the reading is `None`; hold `HostMemory` if `host_available < low_bytes` on this evaluation, or `host_available < target.resident + target.working + margin_bytes`. **No credit for the resident's bytes**: its file-backed pages may already count as available, so a credit would count them twice. The contract states that this is conservative and that evidence measured without offload overstates the host footprint of an offloaded tier.
     - VRAM (when `vram` set and `gpu_layers > 0`): hold `DeviceMemoryUnknown` if `gpu_layers` or the reading is `None`; hold `DeviceMemory` if `device_free < target.vram_bytes.saturating_sub(current.vram_bytes) + margin_bytes`. The delta form cancels the per-process baseline.
     - Sustained: both gates must have passed continuously for `room_hold_ms` (`room_since`), else `Hold::MemorySettling`.
     - Backoff: `memory_backoff = (tier, until)` is set for one `window_ms` after a `HostMemoryLow` step down from `tier`, and after an upshift to `tier` that rolled back. While it is active, a step up to that tier holds `Hold::MemoryBackoff`.
   - **Memory step-down planning.** Same `plan_target` call (custody, quality floor, `max_candidate_p95_ms`, full planner). Only for trigger `HostMemoryLow`, `check_gain`'s latency-improvement clause is replaced by: the target's `resident + working` must be strictly smaller, else `Hold::NoMemoryGain`. A queue-pressure downshift, including one reached through `deferred`, keeps `BelowImprovement` exactly as today.
   - **No deferral.** A `HostMemoryLow` step down that cannot take the queue guard does not call `defer_downshift`; it returns `Hold::PendingPinnedWork` and is re-evaluated next tick from the live streak, so recovery cancels it.
   - **Window budget.** Unchanged: a memory step down obeys dwell, cooldown and the window. To keep a slot for it, a `QueueIdle` step up is held (`Hold::WindowBudget`) when it would consume the last slot of the window and `host_memory` is set.
8. **Executor state** (`adaptive_executor.rs`, logic in a new sidecar `models/adaptive_executor_memory.rs`): each evaluation, before deciding, updates `low_since` (set when `host_available < low_bytes`, cleared otherwise; an unknown reading clears it) and `room_since` (set when both enabled gates pass their size checks, cleared otherwise). Both clear after any switch attempt. Early returns before the readings (no resident, ambiguous resident) leave both unchanged. Readings are taken only for enabled gates.
9. **Status** (all additive): `adaptive_status.rs` snapshot, `ipc/protocol_adaptive_types.rs` `AdaptiveStatusResponse` and its `From`, `ipc/handler_adaptive.rs`, `cli/models_adaptive_cmd.rs`: `host_available_bytes`, `device_free_bytes` (null when not read), `memory_low_ms`, `last_switch_trigger`, and hold codes `host_memory`, `host_memory_unknown`, `device_memory`, `device_memory_unknown`, `memory_settling`, `memory_backoff`, `no_memory_gain`. An older client ignores the new fields.
10. **Start-up log**: when an enabled gate is structurally unreadable (unsupported OS, several devices, layer mismatch), one warning at controller start. The daemon then never steps up past that gate, which is the safe side.

## Fail-closed rules
- No new field in the policy: the readings source is called zero times and the GPU gate is never taken.
- Enabled gate with an unknown reading: no step up. A step down is never blocked by a reading.
- The device read never blocks: `try_lock`, busy is unknown.
- The memory step down cannot outrun cooldown and the window; an unloadable lower tier rolls back as today.

## Tests
Model-free, with the injected readings source:
- policy: legacy file unchanged; each field accepted; refused: `low >= margin`, hold times below 5000 ms, zero values, `vram_bytes` on some tiers only.
- legacy policy: zero reading calls. `gpu_layers == 0` or no `vram`: zero device reads.
- step-up gate: RAM below/at/above; unknown; `u64::MAX` saturation; no credit for the resident (negative control: adding the credit fails a test); VRAM same; layer mismatch reads unknown.
- sustained: one passing sample does not step up; `room_hold_ms` of passing samples does; a failing sample restarts it.
- precedence: streak reached with an idle queue goes down, not up; also with `active_work > 0`.
- step down: obeys dwell, cooldown, window; bottom tier; `NoMemoryGain`; still refused by the quality floor, `max_candidate_p95_ms` and an unverified target.
- deferral: a blocked memory step down is not deferred and is cancelled by recovery; a queue-pressure downshift through `deferred` still fails `BelowImprovement`.
- anti-flap: after a memory step down, with availability equal to `low - 1` plus the freed bytes, the step up holds `memory_backoff` for one window; after a rolled-back upshift likewise.
- window: an idle step up does not take the last slot when `host_memory` is set.
- unknown reading clears the low streak. Gate held by another thread: the step returns the unknown hold without blocking.
- status, IPC, CLI: every new hold code is distinct; the trigger round-trips; `last_switch_cause` is unchanged; an old-shape response still parses.
- negative controls, each must fail at least one test: gate bypass; unknown passes; streak never resets; gain check skipped for a queue downshift; backoff removed; blocking lock.
Native, GPU host (owner approves the batch): D6 with fitting margins → unchanged 9/9 and trigger `queue_idle`/`queue_pressure`; `vram.margin_bytes` above free VRAM → no upshift, hold `device_memory`; RAM shortage produced by a test-owned process that commits and touches its pages → step down with trigger `host_memory_low`, no re-upshift during backoff; the run records that host availability recovered after the process exits.

## Files
New: `models/adaptive_readings.rs`, `models/adaptive_memory_gate.rs`, `models/adaptive_executor_memory.rs`, `models/adaptive_policy_memory.rs`, each with a tests file.
Changed: `memory/host.rs`; `engine/gpu_admission.rs`; `engine/gguf/offload_devices.rs`, `offload.rs`, `mod.rs`; `models/accelerator_availability.rs` (doc); `models/adaptive_policy.rs`, `adaptive_policy_load.rs`; `models/adaptive_controller.rs`, `adaptive_controller_plan.rs`; `models/adaptive_executor.rs`, `adaptive_executor_facts.rs`; `models/adaptive_runtime.rs`; `models/adaptive_status.rs`; `ipc/protocol_adaptive_types.rs`, `ipc/handler_adaptive.rs`; `cli/models_adaptive_cmd.rs`; their existing test files; `scripts/qualification/adaptive_native.py`; `docs/IPC_PROTOCOL_SCHEMA.md`, the adaptive operator contract and `docs/release/V1_MILESTONE_GATES.md`.
Razor (limits 250 lines, 40 per function, nesting 3):
- `adaptive_step_signals` is already 63 lines: the guard-and-execute arm moves to `adaptive_executor_memory.rs`'s sibling helper `attempt()`; the function ends under 40.
- `plan_target` is already 46 lines: offer and selection construction moves to a helper; the gate call adds one line.
- `adaptive_status.rs` (242): hold-code mapping moves to a new `adaptive_status_codes.rs`.
- `adaptive_controller.rs` (251): `direction` and the new precedence move to `adaptive_memory_gate.rs`'s sibling `adaptive_direction.rs`.
- `adaptive_controller_tests.rs` (242) and `adaptive_executor_tests.rs` (233) are not grown; new tests go in the new test files.

## Audit conditions (binding; they override the Design where they differ)
C1. **Timers are bound to what they measured.** `room_since` is `(ModelHandle, target_tier, Instant)` and `low_since` is `(ModelHandle, Instant)`, like `deferred`. Both clear on any early return, on a handle or target change, when there is no step-up target, on an unknown reading and after any attempt. Tests: a resident change and a no-resident gap each restart both timers; an unknown sample restarts `room_since`.
C2. **VRAM gate order.** Resolved layer count `None` → unknown (hold); `Some(0)` → gate off, zero device reads; `Some(n) != measured_gpu_layers` → unknown; otherwise gate. `measured_gpu_layers == 0` is refused; `vram_bytes` on a tier without a `vram` block is refused.
C3. **Visibility.** `single_device_memory` stays `pub(in crate::engine::gguf)` in `offload_devices.rs`, is re-exported `pub(super)` from `offload.rs`, and reaches `gpu_admission` through a `#[cfg(feature = "gguf")] pub(crate)` wrapper in `gguf/mod.rs`. It filters zero devices itself (`discover()` errors on none). `device_headroom` takes `try_lock` first, in its feature-independent part, then the backend and the read.
C4. **Backoff only with the new fields.** `memory_backoff` is set and consulted only when `host_memory` or `vram` is configured: after an upshift ending `RolledBack`, `RollbackFailed` or `Unknown`, and after a `HostMemoryLow` step down that ended `Switched`. Tests: a legacy policy retries after cooldown following a rollback; a queue-pressure downshift sets no backoff; backoff is per tier and expires.
C5. **Stated limit.** The executor still needs the queue guard and zero in-flight work, so under continuous work on the resident a memory step down does not fire. The operator contract says so. Executor tests with a real `RequestQueue` and limits: blocked memory step down → `PendingPinnedWork`, nothing deferred, no downshift after recovery; a blocked queue downshift still defers and later reports trigger `queue_pressure`.
C6. **Readings reach status.** The last readings live on `ExecutorState`, are passed to `record_step` and cleared on early returns. The trigger on `LastSwitch` is a `pub` type. Absent values are omitted on the wire (not null). Test: `memory_low_ms` carries the right value.
C7. **Window.** `host_memory` with `max_switches_per_window < 2` is refused, and so is `window_ms < room_hold_ms`. `attempts_within` becomes `pub(super)`. Tests: a memory step down and a queue downshift may each take the last slot; a legacy idle step up may too.
C8. **Hold times.** "Sustained" means at least two samples and elapsed time `>=` the hold time.
C9. **Razor.** `start_from_env` (38 lines) gets a helper for layer resolution, readings and the warning. The new policy types live in `adaptive_policy_memory.rs`. `AdaptiveSignals` gains one `memory: MemoryInputs` field deriving `Default`, so existing test literals change by one line each. New native scenarios go in a sidecar script, not `adaptive_native.py` (242 lines).
C10. **Docs.** The amendment to the no-probe rule is also made in `accelerator_observation.rs`.
C11. **Pre-emption.** When the low streak is active but the memory step down holds `NoMemoryGain`, evaluation falls through to the queue signals.

Errata from the code review (2026-12-23):
- C1: "when there is no step-up target" clears the **room** streak only. Clearing the low streak there would stop a memory step down from the top tier.
- C2: with the VRAM gate off at zero layers and no `host_memory` block, no memory rule applies at all (no settle time, no backoff).
- Device reads happen only on a tick where an idle step up can be decided, and at most once per second.

Known and accepted: a gate that is looser than the load preflight costs one unload, failed load and rollback per window (growing backoff is a later design choice); with three or more tiers a second memory step down waits out the window.

## Not verified by this plan
- Cost and thread-safety of listing backend devices at the evaluation rate next to inference; the implementation measures it on the GPU host and, if it is not negligible, reads the device at most once per second.
- Whether the Linux syscall filter permits `/proc/meminfo` or a device query; the filter kills on unknown syscalls, so this must be settled before the gates are enabled on Linux (post-v1). Until then the Linux reading is compiled to `None`.
- What the qualification receipts record as `resident_memory_bytes` for an offloaded tier.

## Later (not in this plan)
- Fit partially: choose an offload layer count that fits.
- Preflight report on a plain `models load`: "needs X, host has Y".
- What holds 221 MiB of VRAM after unload.
- GPU-keyed evidence and planner target.
