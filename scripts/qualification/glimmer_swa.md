# Glimmer sliding-window experiment (#335)

Development only. Use a separate checkout, target directory and CPU host. Keep #289 and signed artifacts untouched. No download or model selection is automatic.

Use a clean isolated checkout with cached locked dependencies and a local [Q4_K_M model](https://huggingface.co/ggml-org/Muse-Glimmer-1.5-30B-GGUF/blob/main/Muse-Glimmer-1.5-30B-Q4_K_M.gguf). From repository root, first run cargo fmt --manifest-path core-runtime/Cargo.toml --check. Stop on any error.

```powershell
python -B scripts/qualification/glimmer_cpu.py "D:\models\Muse-Glimmer-1.5-30B-Q4_K_M.gguf" "D:\evidence\fresh-335"
if ($LASTEXITCODE -ne 0) { throw 'CPU comparison incomplete' }
```

Choose fresh external storage for both target directories and four logs. The driver sets each build mode before its policy and native tests, uses offline locked Cargo and writes result.json only after both builds pass. The native test hashes the model before loading. Preserve failed logs. The selected mode uses normal context creation. The other mode is the comparison control. Keep the raw logs and check the exit code separately. It compares 16 raw greedy token IDs per input, including positions after any stop token. This tests the graph, not chat formatting. Capture native cache logs for each context. At 8192 positions expect 8192 global cells, and 8192 versus 2560 local cells. Check actual allocated bytes separately.

For a dedicated experimental binary only, set GG_CORE_GLIMMER_SWA=reduced **before compilation** with a separate target directory. Unset or full builds retain native defaults. A reduced build refuses incompatible context shapes. The shape check is not an artifact identity check. Only run against the pinned model. Keep full admission estimates and prefix reuse off. Discard the experimental build after evaluation.

Before considering rollout, verify real chat templates and stop IDs, cancellation and cold restart, refill, 16K and 32K, peak private bytes and GPU placement, and compare matched full-cache outputs. Any mismatch blocks rollout. No release or default change.
