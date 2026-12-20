# Glimmer sliding-window experiment (#335)

Development only. Use a separate checkout, target directory and CPU host. Keep #289 and signed artifacts untouched. No download or model selection is automatic.

From core-runtime in a fresh PowerShell process, point GG_CORE_GLIMMER_MODEL at the local [ggml-org Q4_K_M](https://huggingface.co/ggml-org/Muse-Glimmer-1.5-30B-GGUF/blob/main/Muse-Glimmer-1.5-30B-Q4_K_M.gguf). The ignored test checks the publisher SHA256 before loading. Allow room for 19.2 GB of weights and context buffers.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
cargo fmt --check
cargo test --locked --features gguf --lib glimmer_swa_policy
cargo test --locked --features gguf --lib glimmer_swa_native -- --ignored --test-threads=1 --nocapture
```

Require one test executed per filter and exit zero. The native test forces both modes sequentially in one process. It compares 16 raw greedy token IDs per input, including positions after any stop token. This tests the graph, not chat formatting. Capture native cache logs for each context. At 8192 positions expect 8192 global cells, and 8192 versus 2560 local cells. Check actual allocated bytes separately.

For a dedicated experimental binary only, set GG_CORE_GLIMMER_SWA=reduced **before compilation** with a separate target directory. Unset or full builds retain native defaults. A reduced build refuses incompatible context shapes. The shape check is not an artifact identity check. Only run against the pinned model. Keep full admission estimates and prefix reuse off. Discard the experimental build after evaluation.

Before considering rollout, verify real chat templates and stop IDs, cancellation and cold restart, refill, 16K and 32K, peak private bytes and GPU placement, and compare matched full-cache outputs. Any mismatch blocks rollout. No release or default change.
