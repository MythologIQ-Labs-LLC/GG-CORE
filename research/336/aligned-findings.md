# #336 aligned-schedule experiment (research evidence, not qualification)

Probe `probe336.exe` from research/336-qwen4-drift `16358fe9` (dev-signed under the #336 exception,
SHA-256 `E4363610…F7DF55E`), unmodified llama.cpp `1579b025` reference DLLs, CPU only, 8 threads,
CPU_REPACK enabled, same model shards, prompt IDs, penalty and context settings as matrix-1.
Schedules: one = 37, aligned = 12+12+13. Phase A = automatic tiling. Phase B = `GGML_CPU_TILED_MM=0`
set for the child processes only. Each capture configuration ran twice in the order one, aligned, aligned, one.

## Controls
| Control | Result |
|---|---|
| Selftest | exit 0 |
| Capture-off parity with matrix-1 (cpu-one, cpu-split) | byte-identical |
| Observer effect (capture run vs capture-off run, all 8 capture runs) | none: token and score output identical |
| Repeatability (a vs b, all four configurations, all captured tensors) | 0 unequal slices |
| Exe, DLL and model shard digests before/after each batch | unchanged |

The first Phase B capture attempt was cut off by a session exit after its first run. It is preserved as
`B-capture.interrupted-1` and `B-one-a.interrupted-1`; the whole batch was rerun (`campaign-resume.sh`).
The first analysis attempt failed on the last layer (computed for the final position only, so it has no
token axis); its console is `analyze.console.attempt1.txt`. Routing tables cover layers 0-38.

## Answers
1. **Dense projection at 12 and 36: eliminated.** `linear_attn_qkvz-0` is byte-equal at all 37 positions
   in both phases, and so are both `hc_mixed-0` tensors, router logits and top-k at layer 0.
2. **Automatic tiling: the expert operations still diverge, starting at layer 0.** For (position, slot)
   pairs with byte-identical FFN input and the same expert, across all layers where that holds:
   tiled vs vec_dot 36/36 unequal for each of gate, up and down; vec vs vec 264/264 equal; tiled vs tiled
   12/12 equal. First unequal slot: layer 0, `ffn_moe_gate`, position 0, expert 8, which has 8 routed rows
   in the single batch and 2 in its aligned microbatch. Layer-0 experts that cross the threshold:
   8 (8 rows vs 1/2/5), 18 (8 vs 2/6), 25 (9 vs 3), 116 (18 vs 5 in one microbatch). Layer-0 differences are
   at most 3e-7; routing first differs at layer 4; the final logits differ by up to 2.38.
3. **Tiling disabled: the schedules agree through every captured layer.** 34,014 of 34,016 slices are
   byte-equal, including all expert outputs (11,544 slot comparisons per op), all layer residuals,
   `result_norm` and `result_output`. Selected experts are identical at every layer and position.
4. **The two unequal tensors in Phase B are `conv_state_at-0` and `state_predelta-0`.** They have no token
   axis and are captured once per chunk; the comparison pairs the single batch's only chunk with the
   aligned run's last chunk. Every tensor downstream of them is equal, so I read them as chunk-entry
   state that differs by construction, not as arithmetic divergence. That reading is an inference from
   the names and the downstream equality; it was not confirmed in source.
5. **Convergence.** Phase B: step-0 candidates and scores are identical (332 at 23.8912926, 550 at
   23.4300766) and all 96 steps match in token and score. Phase A: the step-0 winner is the same (550) but
   scores differ (23.339241 vs 23.4733009) and the sequences part at step 30.

## What this does and does not show
- On this prompt and build, the 12+12+13 schedule removes the repack remainder difference, and disabling
  the tiled kernel removes the remaining schedule sensitivity entirely.
- The step-0 winner is 550 with tiling and 332 without. Nothing here says which is more accurate.
- One prompt, one model, one host. Consistency alone is not a benefit; no change is proposed.
- `use_extra_bufts=false` is **not** warranted: no residual divergence remains in Phase B.

## Smallest remaining causal investigation
Show the tiled-vs-vec_dot difference in isolation for IQ2_XXS and IQ3_S with captured layer-0 operands
(same rows, both kernels, one process), to establish whether it is summation order only. That is a
kernel-level replay, not a native model run.

## Files
`analysis.json`, `A-one_vs_aligned.json`, `B-one_vs_aligned.json`, `*.routed-rows.json` (rows per expert per
microbatch per layer), `parity/`, `A-capture/`, `B-off/`, `B-capture/` (runs.json with digests), capture
directories `A-*` and `B-*`, `campaign.sh`, `campaign-resume.sh`, `analyze.py`, `regex.txt`, `SHA256SUMS`.
