# Post-v1 Qwen4 drift pilot, issue 336

Standalone research only. No runtime, package, CI or qualification changes.
Use an isolated checkout. Compile probe.cpp as C++17 against the approved
llama.cpp 1579b025 build (include and ggml/include, matching llama and
ggml libraries including a registered CUDA0 and CPU). Use a private
directory with trusted binaries only. Reuse the earlier local diagnostic
link recipe. Record build inputs, host CPU, GPU, driver, toolchain, loaded
library identities, CPU ISA and effective flash attention from logs.
Auto flash attention can differ by device. No inference about CUDA alone.

From research/336 run with Python 3.10+ in the checkout

    python -B -m unittest -v
    python -B compare.py ABSOLUTE_PROBE ABSOLUTE_FIRST_SHARD NEW_PRIVATE_DIRECTORY

Use the approved 38e9fe2 split IQ3_XXS artifact. The runner verifies the
two files against packaging/qwen4-dev/qwen4.manifest.json. Keep the model
read-only. This is separate from daemon custody. Keep logs and traces
private. Use only when the machine is free of release work. No concurrent
inference. No driver, policy, environment or daemon modifications.

The fixed prompt comes from qwen4_steps.py and qwen4_reference_compare.py.
Check against the original 37-token probe before claiming replication.
A token count mismatch stops the run. Never pad, truncate or silently
change tokenization. This diagnostic seeds the repetition window with
the prompt. Compare historical sampler state before attributing drift.

One process per cell, forward then reverse order. Context 8192, batch
and microbatch 512, 8 threads, up to 96 greedy selections including EOG,
repeat 1.1 over 64, deterministic low-ID tie break. CPU requests an empty
accelerator list. Hybrid requests CUDA0 and 99 layers. Both use the same
host expert override. The callback observes non-host MUL_MAT output buffers
and host MUL_MAT_ID weight buffers. These are placement proxies only.
Confirm device/layer and CPU expert logs separately. Unknown placement or
a failed run is inconclusive. Preserve partial directories. No automatic retry.

summary.json uses zero-based steps. Each row records raw argmax and the
top five adjusted candidates as [ID, raw, adjusted]. first_score refers
only to these observed values. Compare each cell to itself first. If any
observed scores vary, withhold cross-cell attribution. Otherwise report
within-device schedule contrasts and fixed-schedule device contrasts,
ending at first unequal ID. Equal IDs do not imply equal tensors or text.
No router IDs, kernel traces, vTensor, Prism or vRAM execution in this
baseline. Only consider targeted tensor capture after locating a difference.
No release pass/fail threshold is defined.

Correction after review (placement check). GG-CORE and this probe enable
op_offload for hybrid. In llama.cpp 1579b025 the scheduler then runs a
MUL_MAT_ID whose batch reaches GGML_OP_OFFLOAD_MIN_BATCH (32) on CUDA0, using
a device copy of the host expert weights. The 37-token single prefill crosses
that threshold and the 13, 12 and 12 token chunks do not. The original check
required every MUL_MAT_ID to read host weights, so hybrid-one would have been
rejected. The probe now prints placement per phase (prefill, generation) as
device MUL_MAT, host-weight MUL_MAT_ID and other MUL_MAT_ID counts. Generation
must use host expert weights in every cell. CPU cells must use no device in
either phase. Hybrid prefill experts on a device copy are recorded, not
rejected. A hybrid schedule contrast therefore compares batch shape and
prefill expert backend together.

## Layer capture (7a58dfae and later)

`probe336 MODEL cpu|hybrid one|split` is unchanged; `aligned` (12+12+13, added in the commit after 8cd93165) keeps the chunk-size multiset of `split` but leaves the only 4-row repack remainder at absolute position 36, as in `one`. Opt-in modes observe prompt chunks only:
`... list DIR` writes every graph node to DIR/manifest.tsv; `... capture DIR REGEX` also saves
raw bytes of nodes whose name fully matches REGEX; `probe336 selftest DIR` captures a known CPU
graph. `capcmp.py` aligns captures by absolute position across schedules; `test_capture.py`
holds the synthetic controls. `capture_runner.py` and `capture_summary.py` are the scripts used
for the evidence in `capture-findings.md`.
`capture_runner.py --exe PROBE [--env NAME=VALUE]` takes the probe path explicitly and applies
`--env` only to the probes it starts. `routing.py` derives routed rows per expert per microbatch
from captured `ffn_moe_topk-<layer>`.
