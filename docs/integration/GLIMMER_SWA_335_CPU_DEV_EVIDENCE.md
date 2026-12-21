# Muse Glimmer 1.5 sliding-window KV, native CPU development evidence (#335)

**Classification:** DEV-CPU development evidence. It is **not** formal qualification, a waiver, release approval, a default-policy change or a dependency change. GPU validation is pending. Nothing on this branch is merged to `main`.

**Issue:** [#335](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/335). Issue summary: [comment 7901574155](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/335#issuecomment-7901574155).

## Sources
| Item | Value |
|---|---|
| Branch | `experiment/335-glimmer-swa` |
| CPU comparison source | `df942084e3ac07650d7e50eb655f7427d1894673` (expected start `5cc1f334` plus formatting and Razor corrections) |
| Compatibility fixes and probes | `f2d044b825ffc1c0874df5aecbdb60793c79e54b` |
| llama-cpp-rs (locked, offline) | `dialai-ca/llama-cpp-rs` `8057364c9055b371cd81a5a37d4b3c1cf5e7df7b` (llama-cpp-2 0.1.162) |
| llama.cpp | `1579b02545274244eb159d204218d8dfab37baf0`, built `RelWithDebInfo`; Rust tests use the dev profile |
| Toolchain | rustc 1.97.0, cargo 1.97.0 |
| Model | `ggml-org/Muse-Glimmer-1.5-30B-GGUF` `Muse-Glimmer-1.5-30B-Q4_K_M.gguf`, 19,246,235,712 bytes, SHA-256 `46f1b94507d91fe7ffe943504e99e6c82dd763ba7cb380de85d9f6cbca16719a` |
| Model metadata | `muse-glimmer`, 52 layers (13 global, 39 SWA, window 2048), n_embd 6656, heads 32/2, key/value length 128, vocab 202048, BOS 200000, EOS 200001, EOM 200007, EOT 200008 |
| Reference | `meta-models/muse-inference` `2324b706`: `tokenizers/glimmer_1_5/chat_template.jinja`, `tests/test_glimmer_1_5_tokenizer.py` |

**Host:** an isolated Linux cloud container with 4 vCPU (Xeon @ 2.3 GHz, AVX-512, VNNI, AMX), 15 GiB RAM and no swap. It used its own checkout, target directories, model path and evidence storage, separate from all #289 work, packages and signed artifacts.

## 1. Source gate
- `cargo fmt --check` failed at `5cc1f33` on `glimmer_swa.rs`. Fixed in `df94208`.
- Section 4 Razor: `glimmer_swa_native` (about 80 lines, closure nesting >3) and `glimmer_cpu.run` (about 45 lines, nesting >3) were split into helpers. Behaviour is unchanged: same pin, prompt, lengths, full-then-reduced order, 16 raw IDs, log events and result gating. `glimmer_verify.py` was not changed.
- Binding check: llama.cpp `1579b02` registers `muse-glimmer`. llama-cpp-2 provides `with_swa_full` and `swa_full`. The `creating non-SWA/SWA KV cache, size = N cells` logs match the verifier, and the reduced size is `GGML_PAD(min(8192, 2048 + 512), 256) = 2560`.
- `cargo clippy --locked --offline --no-default-features --features gguf --all-targets -- -D warnings` is clean for `GG_CORE_GLIMMER_SWA=full` and `=reduced` at `df94208` and at `f2d044b`.
- Python: `test_glimmer_cpu.py` and `test_glimmer_verify.py` pass (6 tests, 83 subtests).
- Lib suite (`--features gguf --lib`) at `f2d044b`, in both modes: 1,713 passed, 1 failed, 5 ignored. The failure is pre-existing (see section 6).
- After the owner's fix `1d99f182` was cherry-picked as `ed4426e`: default-feature clippy passes, the gguf lib suite passes 1,714/1,714 (5 ignored) in 3 consecutive parallel runs, and default-feature `--lib` passes 1,587 (1 ignored).

## 2. Native CPU comparison
Command, from the repository root at `df94208`:
```
python -B scripts/qualification/glimmer_cpu.py <model.gguf> <fresh evidence dir>
```
Result: rc=0 in 18,136 s, and `result.json` reads `{"source": "df942084…", "classification": "DEV-CPU", "builds": ["full", "reduced"], "matched_ids_per_build": 112}`.

| Build | Policy test | Native test | Prompts | Matched greedy IDs | Cache cells (global / local, per pair) |
|---|---|---|---|---|---|
| full | 1 passed, 0 failed, 0 ignored | ok, 9,088 s | 2047, 2048, 2049, 2559, 2560, 2561, 6144 | 112/112 | 8192/8192 vs 8192/2560 |
| reduced | 1 passed, 0 failed, 0 ignored | ok, 8,607 s | same | 112/112 | same |

- `glimmer_verify.py` on each native log printed `7 comparisons, 112 matched token IDs, 14 cache pairs confirmed`.
- The logs contain no warnings, errors, NaNs or panics; the only match is GG-CORE's own `set_abort_callback`.
- The test hashed the model before each load.
- Log SHA-256: `full-native.log` `440832ff6ae9b4ceb466ce83b2b5ca5c24e0ffb6d01e45d76da1de6fd21af5a8`, `reduced-native.log` `818965d271d9dc522e6552a4ae8e4e63d48aebbb2a5c7610737e6b7c75a2d749`, `result.json` `ded48b0424a32cd09752b643ecda760809e7ea3c4017c7c6e1777305e3ef7647`. The raw logs (about 4 MiB each) remained in the evidence container and are not committed.

**Incident:** a first attempt was OOM-killed by the container's memory cgroup during the full native test. A concurrent compile had been started beside the 11.9 GB test process. Prompts 2047, 2048 and 2049 had already matched 16/16. That attempt is preserved as incomplete. The passing run above ran with no concurrent load.

## 3. Physical memory and timing
Probe: `glimmer_swa_measure` (ignored dev test) on the reduced build. It alternates full and reduced contexts, 2 repetitions per mode, with a 2048-token prompt and 16 greedy decode steps. Snapshots come from `/proc/self/status`, `smaps_rollup` and glibc `mallinfo2`.

| Component | Measurement |
|---|---|
| CPU_REPACK weights (anonymous, private) | 11,122.3 MiB, equal to the glibc mmap'd heap after load |
| Mapped weights resident (RssFile) | 1.75–2.2 GiB, fluctuating. This 15 GiB host cannot keep the about 7 GB mapped remainder resident |
| Native KV | full 104 + 312 = 416.0 MiB; reduced 104 + 97.5 = 201.5 MiB; **−214.5 MiB** |
| Compute buffer (reserved) | 488.65 vs 470.15 MiB (−18.5 MiB, smaller attention mask) |
| Reserved per context (mmap'd heap) | +1,017.4 vs +784.4 MiB (**−233.0 MiB**) |
| Resident anonymous = Private_Dirty, after creation | +417.1 and +424.5 vs +209.8 and +209.7 MiB (**−207 to −215 MiB**) |
| Resident anonymous after prefill and decode | +441.8 and +446.3 vs +230.6 MiB (**−211 to −216 MiB**) |
| Total RSS | 13.0–13.4 GiB |
| Reclamation after the context is dropped | mmap'd heap returns exactly to its post-load value; RssAnon within 4.4–8.9 MiB of load. `malloc_trim(0)` frees about 4 MiB, so the allocator retains no KV |
| Context creation | full 263 and 228 ms; reduced 93 and 97 ms |
| Prefill, 2048 tokens | full 4.61 and 5.23 tok/s; reduced 4.43 and 5.61 tok/s (noise exceeds any mode difference) |
| Decode | 0.188–0.196 tok/s in both modes, bound by paging mapped weights on this host. Not representative of a 64 GB host |

**Conclusion (8K only):** the 214.5 MiB per-context reduction holds in native allocation and, within noise, in resident private memory. 16K and 32K were not measured.

## 4. Functional compatibility
Probes are `glimmer_swa_vocab` (vocabulary only) and `glimmer_swa_functional`. Both are ignored dev tests and use synthetic fixtures. They print structure only; no reasoning text is published.

- **Template:** the template embedded in the GGUF is byte-identical to Meta's serving template. SHA-256 `ea996e9c9830d740c1527fbd51a3dd88ef2633bbfce9a6e969b2d617af5f5be3` equals the pin in Meta's tokenizer test.
- **Tokenization:** GG-CORE's production IDs for the rendered prompt (173 tokens) equal Meta's HF tokenizer output and `apply_chat_template(tokenize=True)`.
- **EOG classification:**
  - 200000 BOS: control, not EOG.
  - 200001 EOS: control, EOG.
  - 200007 EOM: control, **not** EOG.
  - 200008 EOT: control, EOG.
- **EOM:** EOM does not end the assistant turn. Generation continues `to=self … <|eom|><|start|>assistant to=user …` and stops at EOT.

### Defects found and corrected in `f2d044b` (`muse-glimmer` only)
1. **Duplicate BOS.**
   - Meta's template writes `bos_token`, and GG-CORE tokenizes with `add_special`. The native result was `[200000, 200000, 200022, …]`.
   - `glimmer_tokens::collapse_leading_bos` now collapses a doubled leading BOS for `muse-glimmer` only.
   - Exactly one BOS now reaches inference.
2. **`<|eom|>` hidden in GG-CORE text.**
   - Unary and streaming detokenization dropped `<|eom|>` but kept `<|start|>` and `<|message|>`.
   - Meta's `response_template` closes `reasoning_content` only at `<|eom|>`. On Meta's fixture, transformers 5.27.1 `parse_response` returned `{reasoning_content: 'plan<|start|>assistant to=user<|message|>answer'}` with **no `content`**, so the user answer was classified as reasoning.
   - `detokenize::Reveal::Glimmer` now keeps `<|eom|>` visible, and the parse equals Meta's reference `{reasoning_content: 'plan', content: 'answer'}`.

Other architectures, including Llama 4, still hide `<|eom|>` and keep duplicate BOS. Unit tests `eom_is_revealed_only_for_glimmer`, `glimmer_duplicate_bos_collapses_once` and `other_architectures_keep_duplicate_bos` cover both sides.

### Generation through production paths (after the fix)
Paths: `tokenize`, `create_context`, prefill, `decode_loop`, `generation_result`, and `stream_in` with the default egress sanitizer.

| Check | Reduced build | Full build |
|---|---|---|
| BOS reaching inference, from the official rendering verbatim | 1 (native `add_special` alone: 2) | 1 |
| Turn 1 | 99 tokens, Stop, recipients `[self, user]`, 1 EOM, non-final message closed by EOM | identical |
| Raw-ID digest, turn 1 / turn 2 | `4413425ea673ce06` / `258277d36004358d` | identical |
| GG-CORE visible text = special-token text | yes | yes |
| Streaming (sanitizer) = unary visible text | yes, 441 characters | yes |
| Turn-2 history = official template rendering | byte-identical, 1,378 characters | byte-identical |
| Continuity (name, number) | yes, yes | yes, yes |
| Cancellation, then recovery | Cancelled after 7 tokens; next request reproduced the 24-token baseline | same |

## 5. Reproduction
- Use a separate checkout and fresh target and evidence directories. Run one model process at a time: on hosts near the memory limit, a concurrent build can OOM the test.
- Dev probes, from `core-runtime/`, with `GG_CORE_GLIMMER_MODEL=<model>` and `GG335_PROMPT_FILE=../scripts/qualification/glimmer_prompt_turn1.txt`:
  - `cargo test --locked --offline --no-default-features --features gguf --lib glimmer_swa_vocab -- --ignored --nocapture --test-threads=1`
  - `GG335_MEASURE_PROMPT=2048 GG335_MEASURE_DECODE=16 GG335_MEASURE_REPS=2 cargo test … glimmer_swa_measure -- --ignored --nocapture --test-threads=1`
  - `GG335_PRIVATE_DIR=<private dir> cargo test … glimmer_swa_functional -- --ignored --nocapture --test-threads=1`. This writes the full transcripts to the private directory, which must never go into evidence.
  - Set `GG_CORE_GLIMMER_SWA=full` or `reduced` before compiling, with a separate target directory per mode.
- Reference checks run in a separate venv holding `gguf`, `jinja2` and `transformers`, using Meta's `tokenizers/glimmer_1_5` directory: `python -I scripts/qualification/glimmer_reference.py {template|render|history|parse|tokens} …`. `glimmer_prompt_turn1.txt` is the `render` output (SHA-256 `377ed093589d904acf222b16143784baf63d2158db60675af9f7c163f9132dd9`).
- Probe log SHA-256:
  - vocab `7ff0c4a3…`
  - measure `e3c318cf…`
  - functional (reduced) `7564542d…`
  - functional (full) `aeb9a8d5…`
  - parse `46bfb230…`
  - history `9fd95aa1…`
  - tokens `83b677cf…`

## 6. Other findings
- **Pinned `muse-glimmer.cpp` versus upstream b13489:** upstream only moves the final-layer `inp_out_ids` row selection earlier. Every operation in between works row by row, so this is a prefill efficiency difference, not a correctness defect.
- **Pre-existing, outside #335 (present at the unmodified base `df94208`). Both are resolved by the owner's #289 commit `1d99f182` (`fix/289-default-build-and-fixture`), cherry-picked onto this branch as `ed4426e`:**
  - Clippy with default features failed on `core-runtime/src/engine/gguf/offload_gguf_dir.rs:29`, an unused `read_arrays` import from #289 `eed82f5`. It is now gated on `feature = "gguf"`. At `1d99f182`, clippy `--all-targets -D warnings` passes for default, gguf, advanced, ffi and onnx (onnx needs `protoc`).
  - `models::split_custody::tests::pinned_split_files_pass_and_are_rechecked` failed in the full parallel lib suite but passed alone. Cause: the panic at line 83 is the "replaced file must fail the recheck" assertion. After `remove_file`, the same-size replacement could reuse the freed inode, and `FileIdentity` is (size, device, inode). The fix keeps the original file alive, so the replacement gets a distinct inode. The gguf lib suite passes 5/5 at `1d99f182`; the unmodified base failed 2/2.
  - Owner observation, not changed: custody identity cannot detect a same-size replacement that reuses the original inode. The module documents identity as path-identity evidence, not proof of content. Adding, for example, ctime would be an L3 custody design decision for the owner.
- **No CLI Glimmer template:** GG-CORE's fixed `ChatTemplate` list has no Glimmer entry, so CLI chat formatting for Glimmer is unsupported.

## 7. Governance and open owner actions
- No `qortara` CLI or repository-inspection MCP was available on this host. Lifecycle gates are NOT_RUN, and nothing was recorded in `.qortara/`.
- `f2d044b` is an L2 logic change (tokenize and detokenize) without an audited plan. It is experimental development code and needs an owner-audited plan and review before any adoption.
- **Pending:**
  - GPU validation after #289 contention ends.
  - 16K and 32K.
  - Unload and restart.
  - Coding correctness.
  - A standalone llama.cpp cross-check.
  - Measurement on the 64 GB Windows target.
