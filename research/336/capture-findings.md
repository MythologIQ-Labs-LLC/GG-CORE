# #336 CPU layer capture: earliest divergence, 37-token batch vs 13+12+12

Probe: research/336-qwen4-drift 7a58dfae, built on host (MSVC 19.44.35229) against the
signed 1579b02 reference DLLs; probe336.exe dev-signed under the #336 exception
(signtool verify /pa passed, signer MythologIQ Labs, LLC), SHA-256
879AA01600C4F19C55B92433248C2088BD131EE3F3FFC5428D0C2F6762C95EB6.
CPU only, 8 threads. Model shard digests checked before and after every batch (runs.json).
Baseline matrix-1 executable and evidence untouched.

## Controls
- Synthetic: test_capture.py, 6/6 pass including the native selftest (strided view with
  token axis 0, f16, i32 argsort, token axis 2).
- Capture off (parity/): stdout byte-identical to matrix-1 0-cpu-one.txt and 1-cpu-split.txt.
- Observer effect: list/, light/ and l0/ runs (4 per capture set) give stdout byte-identical
  to the baseline; no score or winner moved. Capture is per-node sync, so RMS_NORM+MUL fusion
  could split, but no numerical effect was observed at the recorded precision.
- Repeatability: each schedule twice per capture set; 0 unequal slices between repeats.

## Result (light/ then l0/)
Everything before the first layer-0 matmuls is bit-identical across schedules
(input embedding, hc_init, hc_norm-0, hc_gate-0, hc_mixed-0 at all 37 positions).
Two independent first divergences, both in layer 0 (recurrent layer):

1. Dense MUL_MAT `linear_attn_qkvz-0` (blk.0.attn_qkv_gate.weight, q4_K, repacked q4_K_8x8)
   differs only at positions 12 and 36 (max abs 5.7e-6) with identical input rows.
   repack.cpp forward_mul_mat processes src1 rows in groups of 4 (4-row q8 quantization +
   gemm) and the ne11 % 4 remainder rows with gemv. Single batch: 37 = 36+1, so position 36
   is the remainder. Split: 13 = 12+1, so position 12 is the remainder; chunk 2 (12 rows) puts
   position 36 in a gemm group. Observed positions match exactly. Position 36 is the final
   prompt position, so its logits carry this difference from layer 0. The difference at 12
   propagates through the short conv (12..15) and the delta-net recurrence (12..36).
2. MoE MUL_MAT_ID (`ffn_moe_gate/up/down-0`, iq2_xxs gate/up, iq3_s down) differs from
   position 0. Restricting to positions whose FFN input is bit-identical (0..11, 21, 25,
   27, 29, 33) and classifying each (position, expert) by the rows routed to that expert in
   its ubatch (tiled kernel when >= 8 rows, ggml_tiled_min_batch; vec_dot otherwise):
   tiled vs vec_dot 18/18 unequal; vec_dot vs vec_dot 0/117; tiled vs tiled 0/1.
   Expert IDs and normalized weights are equal where inputs are equal.

## Causal check (notiled/, GGML_CPU_TILED_MM=0, one run per schedule, research probe only)
With the tiled path off, MoE expert outputs are equal at every identical-input position;
the only remaining layer-0 source is linear_attn_qkvz-0 at 12 and 36.
Step 0 under this switch: single 332 23.8912926 / 550 23.4300766; split 550 23.6905937 /
332 22.8733368. The winners swap in BOTH schedules, so the schedules still disagree and the
step-0 top-2 margin (0.1-0.5) is within kernel-path rounding. This is not a remediation.

## Not established
- Whether the chunked delta-net or attention would diverge with identical inputs: confounded,
  because their inputs already differ from position 12.
- Layer 0 experts are iq2_xxs/iq3_s, not IQ3_XXS; no IQ3_XXS expert operand is implicated yet.
- No defect claim: both mechanisms are batch-shape-dependent kernel selection with different
  rounding, not shown to be incorrect math.

## Smallest next experiment
Probe option to load without CPU_REPACK (llama_model_params.use_extra_bufts = false) plus
GGML_CPU_TILED_MM=0, both schedules twice, capture all layers: if the first unequal slice
moves to a recurrent/attention chunk-boundary op, investigate state accumulation there; if
all positions match through result_output, the drift is fully explained by row-count-dependent
kernel selection. Minimal independent repro for (2): one expert slice of
blk.0.ffn_gate_exps (iq2_xxs) and one captured hc_mixed-0#1 row, multiplied through the tiled
kernel (>= 8 rows) and vec_dot (< 8 rows).
