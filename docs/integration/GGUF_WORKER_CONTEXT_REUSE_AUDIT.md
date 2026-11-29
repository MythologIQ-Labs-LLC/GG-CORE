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
