# L3 adversarial audit: GGUF worker context reuse

- **Plan:** `GGUF_WORKER_CONTEXT_REUSE_PLAN.md`
- **Code base:** `f6170bc` (#226)
- **Auditor:** an independent Claude Code (Opus 5.5) subagent with read-only access, separate from the plan author.
- **Date:** 2026-11-29

## Rounds

| Round | Verdict | Blocking findings | Resolution |
|---|---|---|---|
| v1 | **VETO** | **1** `self_cell` is not available under `gguf`.<br>**2** Embedded contract regression; contexts allocated before reservation.<br>**3** Public constructor left unprepared.<br>**4** Per-call ceiling bypassed by `Some(0)`.<br>**5** Capacity fixed from transient state.<br>**6** Discarded slots never refilled, so a tenant can exhaust the pool.<br>**7** Reset under the pool lock.<br>**8** Razor file layout. | Plan v2 |
| v2 | **VETO** | **A** Refiller join on an executor or the shared release thread.<br>**B** Discard and refill ordering.<br>**C** Thread split conflated with capacity. | Plan v3 |
| v3 | **VETO** | **K1** Timer retry and duplicate enqueue break one creation per slot.<br>**K2** Drop routing listed per caller instead of in `Resident::drop`.<br>**G** The refusal belongs in `load_reserved`. | Plan v4 |
| v4 | **PASS**, with conditions | None | — |

## Conditions to verify at substantiation

1. **Release signal.** `done` becomes a field of `Resident`. It is sent only at the end of the drop body, on whichever thread runs it. `release()` and `finish()` no longer send it after the drop. It stays unsent on a retain-on-panic or a failed spawn. A test checks that the watch stays false until the slow drop has completed and the budget has been credited.
2. **Routing without a guard.** Blocking-release routing applies whether or not a guard is present.
3. **Conditions D–J** in the plan's v3 amendments, as amended by v4:
   - **D:** refill retry, fail-fast and logged status;
   - **E:** Windows timer bound;
   - **F:** `n_seq_max` on params;
   - **G:** refusal in `load_reserved`;
   - **H:** FFI and Python error codes;
   - **I:** N7 memory headroom recorded;
   - **J:** ONNX wording.
4. **Owner acceptance of the worker-binding interpretation.** The plan's §9 replaces static affinity with an exclusive lease and capacity equal to the worker-loop count. This is a merge gate. It is not a safety finding.
5. **N7 R5, R6 and R7** must hold on the exact new head on `ggcore-qual`, with the thresholds unchanged and host load recorded.

## What the auditor confirmed as sound

- **`self_cell` ownership and drop order:** the dependent drops before the owner, and Send is derived without a new `unsafe impl`.
- **Reset and reserve:** `llama_memory_clear` does not set `sched_need_reserve`, so a reset does not move the reserve cost onto the next request's first decode.
- **Stale logits:** `output_reserve` resets the output IDs on every decode, so a stale logit is never sampled.
- **R5 timing:** the S3 trace is emitted before the reset in the lease drop.
- **Leases in the daemon:** daemon leases stay within the concurrency slots.
- **Resident release:** it still waits for the last `Arc<dyn Model>`.

## Post-qualification findings (2026-11-30)

The `8f0e267` qualification (gate, N7 R1-R8 on the second, contention-free attempt, probes) is kept as **historical evidence**. It does not cover the corrections below.

**Condition 4 is satisfied.** On 2026-11-30 the owner accepted the worker-binding interpretation: exclusive prepared-context leases, with capacity equal to the worker-loop count and no static worker affinity.

### Finding 1: macOS wait-cancel timing oracle (test-only)

- **Failure:** hosted macOS job 141930234211 failed `a_stop_while_waiting_returns_within_the_platform_poll_bound` at 102.56 ms.
- **Cause:** the test started its clock before a 30 ms sleep on another thread, so that thread's oversleep counted against the 80 ms bound. It measured the scheduler, not the pool.
- **Correction:** time now starts when the stop is actually published. Publication happens only after the waiter is confirmed inside the lease loop; its first stop check proves that. The bound is the same 50 ms net budget.
- **New assertion:** the lease returns on the first check that observes the stop.
- **Real-model test:** the wait-cancel test publishes only after wait entry too.
- **Unchanged:** production code and N7 thresholds.

### Finding 2: reservation provenance (admission defect, confirmed)

- **Bypassing paths:** public `GgufGenerator::load_unprepared` + `Model::prepare_slots`, and `prepare_model_with_spec(None)` followed by `register_prepared` into a limits-bearing lifecycle.
- **What went wrong:** both left `prepared_unreserved()` false, so the lifecycle accepted contexts allocated *before* any reservation and charged them afterwards. This broke I2.
- **Related gap:** a pre-load reservation charged to *other* limits was also accepted, so the lifecycle's own budget never saw the model.
- **Correction:**
  - The opt-in flag is replaced by a crate-issued `memory::SlotAdmission`, which `Model::prepare_slots` takes **by value** and the backend keeps.
  - The admitted load path issues it from the exact `ResidentGuard` that holds the slot bytes, after resizing that guard to cover the pool.
  - A limits-bearing lifecycle (`lifecycle_provenance.rs`) refuses:
    - a reservation charged to other limits;
    - prepared slots whose admission is not held by exactly the guard being registered.
- **Properties verified:**
  - **Unforgeable:** private fields and only `pub(crate)` constructors. A `compile_fail` doctest shows outside code cannot call `SlotAdmission::unlimited()`.
  - **Not replayable:** not `Clone` or `Copy`, and consumed by `prepare_slots`. A `compile_fail` doctest shows `.clone()` is refused. Model A's reservation cannot admit model B's slots.
  - **Not detachable:** it matches its guard by identity (a per-reservation `Arc` token), not by limits or size. A resize keeps the identity. Dropping the guard, or swapping in another guard from the same limits, leaves an admission that matches nothing. `Weak` keeps the token allocation alive, so its address cannot be reused.
- **Negative controls:**
  - Fake model (`lifecycle_provenance_tests.rs`):
    - prepared without limits, including with a reservation taken after allocation;
    - prepared against foreign limits, with or without the foreign guard;
    - a dropped or swapped reservation;
    - model A's reservation carrying model B's slots;
    - a foreign weights reservation;
    - admission identity through a resize and after drop.
  - Real GGUF (`lifecycle_provenance_real_tests.rs`):
    - public `load`;
    - `load_unprepared` + `prepare_slots`;
    - `prepare_model_with_spec(None)`;
    - `prepare_model_with_spec(other)`;
    - the real generator's admission refusing a swapped guard and no guard.
  - Positive control: the lifecycle's own limits register the model and release it fully.
- **Evidence:** the VM check of the first correction (`3402399`) caught a fixture-path error in the new real test (the loader's base path was not canonical) before qualification. The re-run is recorded with the corrected head's qualification.
