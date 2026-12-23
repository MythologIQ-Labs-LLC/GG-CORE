# D4 review of the pinned GGUF engine source

Gate M0.4, blocker B3 ([V1_MILESTONE_GATES.md](V1_MILESTONE_GATES.md)); [#289](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/289), [#161](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/161).

| | |
| --- | --- |
| Binding | `llama-cpp-2` and `llama-cpp-sys-2` 0.1.162, `github.com/dialai-ca/llama-cpp-rs` @ `8057364c9055b371cd81a5a37d4b3c1cf5e7df7b` |
| Native source | llama.cpp `1579b02545274244eb159d204218d8dfab37baf0`, the official `v1.1.1` tag |
| Reviewer | An AI agent that wrote no GG-CORE runtime code. **No person has reviewed this source.** |
| Verdict | No blocking finding |
| Owner decision | **Approved for v1 on 2026-12-22**, for this exact revision, knowing that only an AI reviewed it |

Under the gate specification an agent review is not independent acceptance. The owner accepted it for source admission (M0.4). It does not replace the independent security review in M7.2, and it covers no other revision.

## What was checked

**Identity.** `d4_native_source.py` gives the expected inventory: 4,895 files, `5cf699aa...cb40a6e`. The binding commit is on the project's own main branch, 24 commits after the published 0.1.161. No published package contains it.

**Changes since 0.1.161** (wrapper source, build script and C++ shim, read). The build script uses committed bindings instead of running bindgen, and adds no download or command. `copy_state_data` now takes a sized buffer.

**Committed bindings against the C headers** (compiled comparison, Linux x86_64). No mismatch in 1,049 functions (name, parameter count, every type, C linkage), 62 structures (size, alignment, 373 field offsets and their types), 457 constants and 58 other type definitions. Twelve of thirteen deliberate alterations were caught; the thirteenth, `u32` in place of an unsigned enum, has the same binary layout.

**Offline claim.** The Linux release binary built from this pin has no llama.cpp HTTP client strings and imports no name lookup, TLS or curl function. `build.rs` turns OpenSSL off. Two download blocks exist in llama.cpp's build files (LLVM OpenMP on Windows, KleidiAI on Arm); both are off by default and the build script does not enable them.

**Known vulnerabilities.** Fixes for CVE-2026-116829, 116096, 126975, 131832, 131834 and 131835 are present. The published 0.1.161 carries llama.cpp `v0.6.0` and lacks four of them. This covers the advisories that two searches returned, not every llama.cpp advisory.

**Licence.** MIT or Apache-2.0 for the binding, MIT for llama.cpp. `NOTICE` names both pins. `cargo deny --frozen check` passes advisories, bans, licenses and sources.

## Findings that do not block

| Finding | Effect on GG-CORE |
| --- | --- |
| Three later llama.cpp fixes are missing: `dd3417b` (detokenize overflow), `9bd3b96` (T5 layer count), `03d923f` (pooling type) | All need a hostile model file. The text path does not call the affected detokenize function. Take them with the next refresh |
| `wrapper_common.cpp`: `llama_rs_fit_params` and the memory breakdown call have no exception guard; `fit_params` does not check the length of `margins` | GG-CORE calls neither. Do not start using them without a guard |
| On a fatal `ggml_abort`, ggml forks and runs `gdb` or `lldb` from `PATH` to print a backtrace | The Linux daemon's seccomp filter denies `execve`. An embedding host has no such filter; it can set `GGML_NO_BACKTRACE` |

## Not checked

- llama.cpp's own code, beyond its tag, build options, the fixes above and the abort path.
- Regenerating the bindings with bindgen, and the bindings on Windows, macOS, Arm or 32-bit targets.
- Network imports of the Windows and macOS binaries.
- Whether C ownership and exception rules hold in every call the safe wrapper makes.
