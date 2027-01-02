# M3.4/M3.5 matched performance campaign (#156 / #154)

**State: model-free screening implemented; native measurements NOT RUN.** This is an
isolated qualification utility, not a new runtime feature, a change to the approved
milestones, release authorization, or independent assurance.

## Scope and evidence table

Use the [owner-approved #160 model matrix](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/160#issuecomment-7925360120)
and [milestone gates at the exact convergence source](https://github.com/MythologIQ-Labs-LLC/GG-CORE/blob/ca35e642c6c9e65dc80bffd3c3f1eaca5bed3835/docs/release/V1_MILESTONE_GATES.md).
OD-13 supersedes the original #151 synthetic CoreForge prompt set: G1 Qwen2.5-0.5B,
G2 SmolLM2-360M, G3 TinyLlama-1.1B (all instruct/chat Q4_K_M), G4 Qwen4-35B-A3B
split GGUF, E MiniLM ONNX embeddings, C DistilBERT ONNX classification. Specify
authorized exact artifacts, tokenizer and input/rubric bytes separately. These labels
do not confer model/download authority. G4 CPU is a diagnostic matching arm only,
not an approved CPU support cell; if fit is not possible keep the reason NOT_RUN.
Windows 11 x64 CPU/CUDA are the current v1 target; other platforms retain
their post-v1 scope. The checklist below is a conservative *planning screen*, not
a new owner-imposed Cartesian matrix or performance budget.

| Path | Exact current scope / source evidence | Decision-grade result |
| --- | --- | --- |
| GGUF Windows CPU | G1/G2/G3; G4 CPU reference only if feasible. Historical secured RC1 sandbox receipt is a different source and concurrency was invalidated. | Current M3.4 NOT_RUN |
| GGUF Windows CUDA | G1/G4; [existing native gate](../../scripts/qualification/gguf_cuda_native_gate.py) checks actual execution and negative tests, not installed parity or per-process memory by itself. | Matched M3.5 NOT_RUN; OD-2 parity tolerance pending |
| ONNX CPU | E/C typed tasks, not generation; separate #171 installed evidence. | Current matched workload measurements NOT_RUN; no generation decode rate |
| Linux CUDA / macOS Metal | Sources/builds are not equivalent to installed platform acceptance; post-v1 scope. | Not ranked |
| BitNet / Hologram / ONNX generation | #51 not planned, #196 rejected under OD-4, ONNX generation outside initial support claim. | No comparable native accelerated-generation receipt |
| Advanced GGUF paths | OD-4 experimental/unqualified (including multi-GPU, flash attention, paged KV, prompt reuse, speculative decoding); OD-18/19 separately authorize memory-aware switching and MoE expert placement, not demonstrated benefit. | No benefit inferred; separate native, security and quality proof needed |

The original [#156 sandbox evidence](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/156#issuecomment-6690245052)
is descriptive history only: release 0.10.0-rc.1, source fd9ee795, virtualized host,
no native TTFT, concurrency invalidated by #163, no current candidate model-fit.
Raw evidence was reported unavailable in the Dec 22 review; do not reconstruct
it from the comment. No speed or hardware ranking is possible from this table.

## Execute model-free evidence screening

Use a read-only copy of the approved evidence directory on a restricted host.
No model/daemon is launched by this script, and no bundle files are written.
The plan must be pinned **before execution**, separately from the resulting index.
An authorized reviewer pins the index after collection. The SHA-256 arguments
must come from that separate record, not from untrusted adjacent hash files.

```powershell
python -I scripts/qualification/performance_campaign.py `
  --plan <approved-plan.json> --plan-sha256 <64-hex-pin> `
  --index <sealed-index.json> --index-sha256 <64-hex-pin> `
  --bundle <read-only-campaign-directory>
```

The script emits JSON to stdout. Exit 0 means a complete metadata screen only;
exit 2 means a HOLD with missing, ineligible or invalid cells; exit 1 rejects the
plan/index. **The report status remains HOLD and release_authorized=false in
every case, even with exit 0.** Synthetic inputs remain SYNTHETIC. Development
classification is a recorded assertion, not self-qualified. No gate permits
auto-retry or silent exclusion. Recheck hashes and review originals independently.
Hash checking is not authenticity, signer validation or semantic attestation.

### Plan schema: gg-core-m34-m35-plan-v1

Strict JSON object (integer values only; no duplicates, floats, NaN or Infinity).
All SHA-256 values are lowercase 64-hex; source commits are 40-hex. The fixture
factory in [test_performance_campaign.py](../../scripts/qualification/test_performance_campaign.py)
provides a runnable, explicitly SYNTHETIC example; never relabel it native.

| Field | Contents |
| --- | --- |
| schema, classification | Schema above; SYNTHETIC, DEV-RUN, DEVELOPMENT-QUALIFIED, or RELEASE-CANDIDATE |
| source_commit, version | One exact source/version for both arm builds; version verified separately |
| host | manifest_sha256, gpu_device_sha256, logical_cpus. Manifest identifies OS build, CPU, RAM, GPU, driver and host/principal; pin before execution |
| security_profile_sha256 | Same secure policy configuration across both arms; record default controls |
| builds | cpu and cuda each containing archive_sha256, exe_sha256, runtime_manifest_sha256, build_recipe_sha256. Manifest binds runtime DLLs, signatures, compiler/dependencies and build configuration. Distinct exact arm packages allowed, not distinct source revisions |
| cases | Each has id, model (#160 label only), model_manifest_sha256, tokenizer_sha256, license_sha256, input_sha256, rubric_sha256, settings_sha256, context, expected_input_tokens, max_output_tokens, greedy. Model manifest records exact file/shard hashes, tokenizer and legal provenance; settings include rendering/chat template, timeout, sampler, seed, resource/admission limits, feature settings and queue policy. No secret or prompt text. For typed E/C max_output_tokens=0 and greedy=false |
| cells | Each has unique id, case, arm (cpu/cuda), threads ("8" or "auto"), mode (warm/after-model-reload), concurrency (1/4/8), waves (>=10 at concurrency 1; >=1 otherwise), unique invocation_id and warmup_id. Explicit matching key: case/threads/mode/concurrency/waves |
| max_bracket_slack_ms | Operator-predeclared positive integer <=1000; maximum margin between sampler endpoints and request wave boundaries. An operational screening bound, not an owner performance threshold |

Coverage gaps are reported separately from record status. The screen looks for
serial 8/auto CPU observations for each of the six approved matrix model labels
(including the diagnostic G4 CPU reference) and matched G1/G4 CUDA, plus G1 1/4/8
contention on both arms. Multiple prompts/configurations can be declared;
all planned rows remain accountable. Owner review can accept or modify the
coverage plan without changing current support promises. If a model/host cannot
be admitted, declare NOT_RUN and retain the blocker, rather than replace it
with another model or quietly reduce the matrix. No CPU CUDA parity threshold
is invented: OD-2 requires owner approval from measured evidence.

### Sealed index and normalized records

Index schema gg-core-m34-m35-index-v1 has plan_sha256 and records, a map from
planned cell ID to {file, sha256} of the normalized JSON record, or
{status: "NOT_RUN", reason: "model-not-authorized"} with a safe reason code.
Omission is also NOT_RUN. One invocation per cell. An interrupted/incomplete
cell retains its original raw files; incomplete normalized evidence is INVALID,
not a success or a reason to delete the attempt. Keep failed attempts in the
archive separately; the predeclared campaign neither selects successful retries
nor replaces failures. Receipt files and attachments are flat filenames within
the provided bundle, bounded, regular non-symlink files.

A record uses schema gg-core-m34-m35-record-v1 and these exact keys:

- binding: source_commit, version, classification, host, security_profile_sha256,
  build (the corresponding arm), case and cell copied from the pinned plan.
- warmup: id (matches predeclared warmup_id), outcome (cancelled), quiescent
  (true), start_qpc, end_qpc and qpc_frequency on the same monotonic clock.
  The warm-up is retained separately, not counted as a measured request.
- host_attestation: idle_physical_host, no_build_download_vm_game (both true).
  These are claims to verify, not proof of a physically idle host.
- security: auth, sandbox, ingress, egress, offline (each true); controls:
  auth_refusal, cancel, deadline, unload_reload, recovery (PASS/FAIL/NOT_RUN).
  Keep exact terminal and refusal evidence; never disable policy to obtain speed.
- device: observed_arm, offloaded_layers, device_sha256 (CUDA measured device;
  CPU null and layers=0). CUDA also requires nonzero measured per-process VRAM.
- memory: peak_rss_bytes, peak_private_bytes, per_process_vram_peak_bytes,
  rss_reclaimed_bytes, vram_reclaimed_bytes, load_ns, unload_ns. Null when
  absent; no inferred device memory or claimed cold-disk behavior.
- resolved_threads: actual numeric thread count (8 for fixed 8; actual auto
  must match across compared arms).
- raw: producer_receipt, host_counters, functional_evidence, each {file,sha256}
  referencing distinct, non-reused, complete, unmodified evidence from this
  invocation. These are digest-checked without parsing/printing raw contents;
  semantic review of producer, security, quality, signer, memory and telemetry
  remains mandatory. Do not point at credentials, raw user outputs or paths
  outside the explicitly approved synthetic evidence bundle.
- waves: ordered exact planned wave count; each object has wave (one-based),
  before and after (unaltered host_load_sampler.py snapshots with QPC frequency,
  logical CPUs, GetSystemTimes ticks and registered daemon PID/CPU ticks), requests,
  start_state (matches warm or after-model-reload) and reload_ns (null for warm,
  positive observed reload duration for after-model-reload).
- requests: exact slot roster 1..concurrency; each row has slot, globally unique
  id, start_qpc, end_qpc, first_text_qpc (null if not observed), outcome
  (ok/refused/cancelled/deadline/failed), failure_code (null only on ok), quality
  (PASS/FAIL/NOT_RUN), accepted_tokens, completion_tokens, truncated, native_method,
  native_ttft_ns, prefill_ns, decode_ns, prefill_tokens, decode_commits,
  greedy_prefix_sha256. Record observed data; unmeasured metrics are null.
  An entirely unattempted row has no timing; missing slot makes that cell
  incomplete/INVALID. Do not invent duration for a NOT_RUN.

QPC window and request overlap are checked, along with same daemon PID, clock
frequency and counter monotonicity across waves. External CPU is recomputed as
the raw capacity-tick weighted average, **strictly below 10%**; equal to 10%,
negative/incoherent counters, missing daemon identity, non-overlap, or padded
brackets cannot produce eligible comparison data. Exclude **only the measured
daemon**, conservatively counting sampler, harness and all other CPU. Any
alternative exclusion set requires explicit owner disposition. No invalid
window is removed from a passing aggregate. A VM cannot prove physical idleness.
Warm-up cancellation is required by this conservative screen; for typed tasks
where the equivalent cannot be obtained, mark the missing control and request
disposition rather than pretend it passed.

### Metric and parity boundaries

- Client total/first sanitized text are computed from QPC stamps. Native TTFT
  and prefill/decode require specific request-attributed native evidence.
  native_method=request-trace, serial-phase-delta or unmeasured. Counter deltas
  qualify only for a serial request, never concurrent attribution or native
  TTFT. Rates use observed prefill token/decode commit counts, not characters,
  guessed tokenization, or client first byte. Completed-request throughput uses
  the measured wave span. Summaries are n/min/median/max, not p95/p99 or SLA.
- Keep the exact accepted rendered token count and truncation observation.
  Typed tasks do not claim generation decode. Quality PASS means the explicitly
  pinned functional rubric passed, not an invented numeric quality budget.
- Matched pairs must be identical on case, context/rendering/sampler/settings,
  thread mode and actual resolved threads, wave count, concurrency, host,
  source, model/tokenizer and accepted input counts; different exact CPU/CUDA
  artifact pins are allowed. Every eligible CUDA row has actual offload evidence,
  not just device detection. Failed/missing controls and samples block comparison.
- For **synthetic prompts only**, an authorized native diagnostic may compute
  cumulative SHA-256 fingerprints of the output-token prefixes (helper
  prefix_fingerprints, domain GGCORE-GREEDY-PREFIX-V1 + NUL, serialized u32 little
  endian IDs). Supply fingerprints, one per generated token, not raw IDs/text.
  The secure IPC path intentionally redacts raw token IDs: never change that
  boundary or request a hidden stream to populate this field. If an exact
  request-bound native diagnostic is unavailable, leave null; comparative
  parity remains HOLD. Report common-prefix lengths and exact equality only;
  **no parity threshold, speed winner, release or architecture decision**.
- Ratios are descriptive paired client latencies only, not performance
  acceptance. Native phase, memory and throughput summaries remain separate.

## Existing runner integration and remaining native capture work

- [bench_packaged_ipc.py](../../scripts/bench_packaged_ipc.py) and
  [pinned_latency_receipt.py](../../scripts/pinned_latency_receipt.py) remain
  unchanged; their version-2 receipts provide client observations and exact
  pins, not QPC wave/host/native timing, request-level security or memory proof.
- [qwen4_perf.py](../../scripts/qualification/qwen4_perf.py) records CLI first
  stdout byte, serial native phase summaries and before-repetition host load.
  Its DEV-RUN result does not prove native TTFT, strict windowed external CPU,
  a matched model/host/build cohort or per-request concurrent phase attribution.
- [gguf_cuda_native_gate.py](../../scripts/qualification/gguf_cuda_native_gate.py)
  and [host_load_sampler.py](../../scripts/qualification/host_load_sampler.py)
  supply useful separate raw evidence. The native gate is not by itself an
  authenticated installed workload receipt. Use existing #184 cancellation
  and #137 reclamation controls without transferring evidence from another
  source or device.
- No existing runner produces this full schema end to end. An authorized
  native collector/normalizer must bind exact request IDs, clocks, per-request
  phase/TTFT and native synthetic-prefix evidence, actual rendered token counts,
  process RSS/VRAM and functional receipts. Do not synthesize new observations
  from historic aggregate summaries. Where existing sources do not expose a
  measurement, mark it null and HOLD. The screen does not solve native telemetry
  collection or grant permission to modify the runtime for it.
- Before any native allocation: agree the exact authorized model fixtures,
  approve the plan and collector, use fresh output and secure physical-host
  environment, then have separate review of the exact signed package, original
  raw evidence and OD-2 parity disposition. M7 release-signed acceptance remains
  distinct from development evidence.

## Remote verification

```bash
python -I -m unittest discover -s scripts/qualification -p 'test_performance_campaign.py'
```

The synthetic full fixture covers all six model labels, 20 cells and 184
measured observations (six matched CPU/CUDA cell pairs), exercising 1/4/8
contention, exact bindings, negative controls and descriptive prefix divergence.
It is deliberately not a native benchmark, fixture download authorization,
review verdict or performance claim.


### Final re-screening of capture-derived records

A record with capture_provenance is deterministically replayed from the
pinned original producer, host, and functional JSON through the same
normalizer before campaign metrics are calculated. Every referenced
functional attachment is digest-checked again, including complete daemon
stderr used for native timing evidence. Editing the normalized summary,
re-pinning the index, removing an attachment, or stripping capture_provenance
from recognized V1/V2 capture input cannot make a cell eligible. The
campaign-wide raw-byte bound now accounts for every nested attachment read (including shared references) as well as
top-level raw records. A shared attachment is permitted only with the same
flat filename, digest and size; it cannot also serve as an invocation raw
file or be copied under another name. Use a sealed, read-only evidence
directory during replay. Older non-capture raw receipts remain opaque
metadata-screen inputs; no independent semantic attestation or acceptance
is granted for any format. This re-screen verifies normalization arithmetic
and file custody, not the truth of the original producer or manually
supplied functional assertions.
