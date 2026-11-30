# Cold-switch coordinator: evidence (#137 / #153)

> **Evidence provenance:** All reported tests, memory numbers and qualifications below belong to historical source `ac27fab` or its named predecessors, not to draft PR #211 or current packaged Windows GG-CORE. They do **not** establish authenticated switch IPC, current-model readiness, error-path reclamation or v1.0.0 release GO. Owner-approved #153 policy was settled later.


**Branch:** `feat/v1-cold-switch-policy-20261113-no-ci`, based on `main` `1032d1ba`, whose tree is the qualified #195+#193+#183 tree `7b895ad3`.
- **Authored tests:** `3c582e65`.
- **Coordinator:** `0cf0c15` → `8ec8089` → `0c83567` (review fixes) → `ac27fab` (Clippy fixes). **Qualified commit: `ac27fab`.**

**Host and scope:**
- **Host:** offline Windows Server 2025 build VM (12 vCPU), rustc 1.99.1. No GitHub Actions minutes were used.
- **Scope:** source tests plus a real-model **in-process** switch. This is **not** authenticated IPC switching, which is not exposed pending #153. It is also not Linux, macOS, GPU, packaged-daemon or installed-product evidence.

## 1. Authored Branch A tests as received (`3c582e65`, batch `v1a`): PASS
- **Checks:** fmt passes; Clippy `-D warnings` passes for default, advanced, ffi, onnx and gguf.
- **Tests:** default 1493 passed; advanced 1628 passed, 3 ignored; full (`onnx,gguf,ffi`) 1594 passed, 1 ignored. 0 failed.
- **The four authored tests**, all run and passing:
  - `cold_a_to_b_to_a_waits_for_held_weights_and_preserves_identity`;
  - `speculative_warm_replacement_cannot_evict_current_model_to_fit`;
  - `release_timeout_cannot_be_interpreted_as_permission_to_reload`;
  - `missing_target_preflight_does_not_disrupt_current_model`.

## 2. Coordinator (`ac27fab`, batch `v1e`): PASS
- **Checks:** fmt and Clippy `-D warnings` pass for the 5 feature sets.
- **Tests:** default 1510 passed; advanced 1645 passed, 3 ignored; full 1612 passed, 1 ignored. 0 failed.
- **17 model-free coordinator tests**, all run and passing:
  - **Success and refusals:** A→B→A; stale handle; wrong source; target already loaded; same model; wait too long; unrecorded source; over-budget estimate; preflight failure.
  - **Recovery:** release timeout gives `ReleasePending`; B prepare failure leads to rollback; register resize refusal leads to rollback; B failing readiness is retired before A returns; a release timeout during recovery is reported; a changed source is never restored.
  - **Concurrency and failure:** concurrent operators are busy or bounded; a dropped caller does not interrupt the switch; a task panic reports unknown state.
  - **Sources:** a source never attaches to an unloaded handle; a bypass unload drops the source; `unload_expected` refuses a mismatch; operator load records the source and respects the authority.
- **Earlier failed batches, for the record:**
  - `v1c` (`8ec8089`): Clippy failed with `dead_code` on the deliberately unexposed coordinator and an extern-declaration clash in the test probe. Its tests passed, and so did the real switch.
  - `v1a`: the Branch B leg did not run because of a shared-runner `PATH` defect. Its results file falsely showed exit 0. Results are now judged only from test output.

## 3. Real-model in-process cold switch (batch `v1e`; raw `V1_COLD_SWITCH_REAL_v1e.txt`)
- **Fixtures** (provenance-verified, Q4_K_M), under base path `C:/ggv1mc`:
  - Qwen2.5-0.5B `74a4da8c…`;
  - SmolLM2-1.7B `77665ea4…`;
  - Phi-3.5-mini `e4165e3a…`.
- **Path:** the canonical operator path (`load_model_operated`: authority, hash before load, identity re-check, budget, register, recorded source), then `spawn_cold_switch` with a 120 s release bound.
- **In-flight request:** a 96-token greedy request on A was running when admissions closed.

| Pair | A→B release / load | Private bytes A → B → A | Budget A → B → A → end | In-flight on A | A output after return |
|---|---|---|---|---|---|
| Qwen→SmolLM2→Qwen | 1004 ms / 25.8 s | 79 → 753 → 81 MB | 485 MB → 1054 MB → 485 MB → 0 | completed once | identical (`368b1423…`) |
| Qwen→Phi-3.5→Qwen | 1010 ms / 57.5 s | 81 → 1261 → 81 MB | 485 MB → 2392 MB → 485 MB → 0 | completed once | identical (`368b1423…`) |

- **Behaviour:**
  - A is refused (closed to admissions) right after each switch.
  - B answers.
  - The return switch B→A released immediately (0 ms), because nothing held B.
  - The final unload of A released fully, `(true, 0)`, with the budget at 0.
- **Load time:** it is dominated by the hash-before-load read plus the native load. Phi-3.5 is 2.4 GB.
- **Open finding: handle count.**
  - Pair 1: baseline 79 → 92 → 105 → 105 → 104 at the end.
  - Pair 2: 104 → 105 → 117 → 117 → 116.
  - Loading a model family for the first time adds about 12 handles that are not returned at unload. Two runs, `v1c` and `v1e`, show identical counts.
  - This is consistent with one-time per-architecture native initialisation, but a leak is not excluded. Repeated same-pair cycles are needed to tell them apart. It is **not** claimed as clean resource reclamation.

## 4. Independent reviews
- **Plan L2 audit:** VETO, then PASS with conditions R1–R5, all met.
- **Implementation review:** APPROVE WITH CONDITIONS; findings 1–10 fixed in `0c83567` (see the plan's "Independent review" section).

## Not established
- Authenticated IPC switching (blocked on the #153 policy).
- GGUF↔ONNX switching.
- 1, 4 and 8 concurrent clients during a switch.
- Restart and readiness across a daemon restart.
- Wrong credentials and prohibited paths over IPC: covered by the existing #183 and #106 tests, not re-run as switch scenarios.
- Repeated-cycle handle stability.
- Linux and macOS.
- GPU.

## WS2 completion (2026-11-30)

> **Status: source only. Nothing in this section is compiled, tested or qualified yet.** The authoring host's WDAC policy blocks Cargo build scripts, so the code below was written and `cargo fmt`-formatted only. It must be built, linted and tested in the offline qualification VM before any claim rests on it. No results are reported here.

**Branch:** `ws2/switch-completion-20261130`, from draft PR #211 head `50069a7b` merged with #226 corrected head `a364be4a` (worker-owned reusable GGUF contexts, `SlotAdmission` provenance).

**Merge with #226.** #226 owns admission, preparation and lifecycle provenance; #211 owns switching. The switch target loader (`CanonicalPreparer`) now calls `prepare_model_with_spec(PoolSpec::daemon(workers))` explicitly, so B's prepared contexts carry a `SlotAdmission` issued from B's own reservation and B's registration under limits passes `lifecycle_provenance::check` unchanged. Rollback restores A through the same preparer and the same check.

### Implemented
1. **Authenticated CLI switching.** `gg-core-cli models switch <from_id> <expected_handle> <to_path> <to_id> [--wait-ms N] [--operation-id HEX64]` and `models switch-status <operation_id> [--wait-ms N]` (`cli/models_switch_cmd.rs` and sidecars). They use `CORE_AUTH_TOKEN` through the existing authenticated client; `to_path` stays daemon-relative and is validated server-side. Without `--operation-id` the CLI draws 32 bytes from the OS CSPRNG (`rand::rngs::OsRng`, already a dependency) and prints the ID before sending. It then polls on fresh authenticated sessions, within a bounded total wait (two release waits plus two load budgets), until the phase is not `running`. Exit codes: 0 `loaded_unverified`; 1 `refused` or a protocol/auth error; 3 connection/timeout or still running; 4 `release_pending`; 5 `rolled_back_unverified`; 6 `rollback_failed`; 7 `unknown`. `models list` now shows `HANDLE` and `ID` columns (appended after the historical ones), and the listing carries an additive `model_id` for authenticated sessions, because the display name is the file stem and can differ from the ID a switch needs.
2. **GGUF→ONNX transitions, reported truthfully.** No refusal was added: a task change is an intended capability. `ModelSource` records the backend the canonical plan selected for the verified bytes; the switch outcome carries a `TargetProfile` (backend plus `Model::capabilities()` of exactly the registered instance). The status response gains optional `to_backend` and `to_capabilities`, also stated in `detail`. Both are omitted in every other phase; a compatibility test parses new responses with the pre-WS2 shape and old responses with the new type.
3. **Rollback.** The automatic restore-from-verified-source semantics are unchanged. No new rollback policy; `DrainBeforeUnload` is still not selectable.
4. **Conservative restart replay.** The journal persists to `<base_path>/state/switch-journal.log` (owner-only directory, one `<sha256> <json>` record per line). At startup, before preload and before the process sandbox, `Runtime::restore_switch_journal` (called once from `runtime_init::preload_models`) reads the file, skips records that fail their digest with a `gg_core::security` warning, turns every operation persisted as `running` into terminal `unknown` with detail "interrupted by daemon restart; not re-executed; verify loaded models", converts expired records to tombstones, keeps the 64-record, 10-minute TTL and 1024-tombstone bounds, and compacts by temp file + fsync + rename. Afterwards each admission is appended **before** the switch starts and each outcome after it, through a handle opened `O_APPEND|O_DSYNC` (`FILE_FLAG_WRITE_THROUGH` on Windows). This matters on Linux: the qualified seccomp allowlist has no `fsync`, `rename` or `mkdir`, so those run only before the sandbox, and the allowlist is **not** widened. Status lookups after a restart return the persisted status, not 404; a reused ID is refused (409). Nothing is ever re-executed. If the state cannot be restored, the daemon still starts and refuses new switches with 503.

### Tests added (not yet run)
- **CLI** (`cli/models_switch_cmd_tests.rs`): argument parsing (arity, handle, wait bounds, repeated and unknown flags), no release-policy option, operation-ID validation, CSPRNG IDs, `switch-status` parsing, phase → exit code and wire name for every phase, status identity check, poll budget, and the `flag_u64` contract moved out of `main.rs`. `models list` table test for the HANDLE and ID columns.
- **Cross-backend, model-free** (`models/transition_backend_tests.rs`): GGUF→ONNX→GGUF reports each target's backend and capabilities and returns the budget; an ONNX target load failure restores the GGUF source; an ONNX target failing its registration check is retired before the GGUF source returns; a GGUF source rewritten on disk during an ONNX switch ends `rollback_failed` with `SOURCE_CHANGED` and loads nothing.
- **Cross-backend, real model** (`models/transition_cross_backend_real_tests.rs`, `#[cfg(all(test, feature = "gguf", feature = "onnx"))]`): the Qwen GGUF fixture (via `engine::gguf::test_fixture`) to the committed tiny ONNX embedder (`tests/fixtures/models/onnx/tiny-embedder`, with a generated model-specific manifest and sha256) and back, then a broken ONNX target that must restore the GGUF source. Skips cleanly without either fixture; `GG_CORE_REQUIRE_REAL_MODEL=1` makes a missing GGUF fail.
- **S9 policy**: the IPC conversion and `ColdSwitchRequest::operator` always use `UnloadThenWait`; the wire request has no policy field; an operator request with an expired wait ends `release_pending`.
- **Restart** (`ipc/switch_journal_store_tests.rs`, `ipc/switch_reconcile_tests.rs`, `ipc/switch_reconcile_handler_tests.rs`): line integrity and torn writes, file bounds, owner-only modes (Unix), persistence round trip, a tampered record rejected, interrupted → `unknown` (exit 7) and never re-admitted, tombstones surviving two restarts, TTL measured across the restart, capacity across restart, 503 when the state directory cannot be restored, and through the handler a reused ID refused with 409 while the persisted status is served instead of 404.

### S9 status: still owner-gated
S9 (#137: "held A stream with release_wait_ms=1000: B never loaded and A serves afterwards") passes only under `DrainBeforeUnload`, which the owner has not authorized. `ReleasePolicy::UnloadThenWait` stays the default and the only policy reachable from IPC, the CLI, config or the environment. Under it, S9's scenario ends `release_pending` (no model serves until an explicit load), as the new tests pin.

### Open owner question: auto-restore of A after a restart
After a daemon restart an interrupted switch is reported `unknown` and nothing is reloaded. Whether the daemon should instead reload A automatically from its recorded, re-hashed source (when A is not loaded and B is not registered) is an owner decision. It is not implemented and not a default. Trade-off: auto-restore shortens the outage, but it acts on stale intent across a restart and could load a model the operator has since replaced.

### Known limits
- The journal's SHA-256 detects corruption and torn appends; it does not authenticate against anyone who can write the daemon's state directory.
- Durability of a record's directory entry on first creation relies on the pre-sandbox compaction (`fsync` of the directory, best effort on Unix).
- Once 1024 consumed IDs are tombstoned, new switches are refused (429) across restarts until an operator removes the state file; this is the existing in-memory bound made durable.
- A record skipped for a failed digest loses its tombstone, so that one ID could be admitted again.

### Still not established
- Compiled and tested behaviour of everything in this section.
- Real GGUF↔ONNX switching (the real-model test exists but has not run).
- The CLI end to end against a packaged daemon, and restart replay against a real daemon restart.
- Journal appends under the Linux seccomp daemon (`O_DSYNC` `write` only, by design).
- 1, 4 and 8 concurrent clients during a switch; repeated-cycle handle stability.
- Linux and macOS; GPU.
