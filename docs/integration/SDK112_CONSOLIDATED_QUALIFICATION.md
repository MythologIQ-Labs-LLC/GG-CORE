# #112 isolated SDK contract qualification

Source basis: convergence `ca35e642c6c9e65dc80bffd3c3f1eaca5bed3835`;
Python candidate `28282e179832058b0a727403ce5a3f48fa1f71bb`;
C candidate `c4fcd10cc397fa126d1a9e1fc51cd7312e77ff52`.
The source changes are combined without integration into the convergence or
release ref. Separate-session audit found and corrected an extra trailing Rust
brace, added a discriminating source regression, and strengthened the second
session's live-token check.

Scope: one non-promoting push-triggered GitHub Actions workflow on
`research/112-sdk-consolidated-qualification`, Windows x64 jobs, exact checkout,
Rust 1.97.0 and Python 3.12, model-free only. This is a development qualification
slice, not an independently accepted stable API contract. No release workflow
invocation, signing, publishing, tag, merge or retry is permitted.

C job: require no-skips PS packaging tests and archive parser tests, format,
clean native ffi-only release-profile build and newly generated matching header,
CLI source/feature identity, authentic app-local MSVC runtime. Execute the exact
portable producer Package shell and the offline builder in dev mode. Extract
each archive, check three SDK byte hashes and valid named COFF imports, verify
runtime provenance and the model-free dependency closure, then compile and
execute an external C consumer against only that archive's header and import
library. Require all declared public symbols in consumer import table and
verify DLL loaded beside the consumer. Exercise config, runtime creation,
auth refusal, error clear, auth success, model count zero, metrics ownership,
session release, runtime destroy. The strict release PE checker remains
unchanged: the isolated model-free check permits only the four authenticated
staged MSVC runtime DLLs to be unused. No clean-image or GGUF/CUDA evidence.

Python job: source contracts and format, native wheel build from exact source,
install one wheel with no dependencies into isolated venv outside checkout,
verify loaded package is from venv, enforce mandatory external tests for
awaitable context protocol, session isolation, exceptional/cancelled exit and
loop behavior. A missing wheel cannot skip the tests. Source and wheel hashes
must be recorded; Python module version is not an exact build-identity receipt.

Report tool failures, skips, and unavailable gates explicitly. No issue
closure until independent owner acceptance and the remaining stable API/ABI/IPC
matrix, cross-version, real-model, lifecycle and release requirements are met.
AGENT_PRINCIPAL_NOT_ESTABLISHED; a hosted run and separate-session source audit
do not constitute formal independent assurance or a lifecycle seal.

## First hosted attempt and isolated runner correction

Exact head `ac3db2e7f1ac1a00b621f3f6acc49223c1c26b0e`,
[run 52364088334](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/52364088334):
both jobs failed before native compilation. The C archive parser passed 13/13;
three PowerShell refusal cases passed and seven positive cases failed on
`Get-FileHash` missing in the legacy child process. The Python job passed five
source checks and formatting but Cargo metadata failed on the locked optional
llama.cpp nested checkout exceeding Windows path limits. No external C linking
or installed wheel tests ran.

The separate-session diagnosis is environment-level, not proven native fix:
PowerShell 7 -> Python -> Windows PowerShell 5.1 can inherit an incompatible
PSModulePath; strip only that variable from the legacy child and require
successful cmdlet discovery and actual Windows PowerShell 5.1 before tests.
Keep all hash checks. Both jobs now apply the repo's existing Git longpaths
policy, Git CLI Cargo dependency fetching, fresh short Cargo home and pinned
observed maturin 1.17.2. Lockfiles and native code unchanged from first attempt.
Three model-free child-environment checks cover exact subprocess parameters,
case-insensitive filtering and preserving the parent/modern shell environment.
This repair branch is deliberately not the workflow trigger. Native verification
of these corrections is NOT_RUN; no second allocation or retry authorized.

## Second hosted attempt and held packaging-hash correction

Exact source `00e08443d1072a91259a7400977f729311e8f329`, [run 52365308718](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/52365308718):
the hosted C job passed 13/13 archive checks and 3/3 child-environment tests;
the explicit legacy child `Get-Command Get-FileHash` check still failed before
any packaging fixtures or native build. Removing inherited PSModulePath was
not sufficient on this host. No conclusion about the root of the missing
cmdlet or C compile/runtime behavior is warranted.

This separately held candidate replaces ONLY the offline packaging/installer
shared SHA-256 primitive with streaming framework SHA256 on literal regular
files, with reparse, directory and read/open failures fatal, lowercase 64-hex
output and disposal. Manifest, file-list, pin, archive and installer checks
remain unchanged. The legacy subprocess still must report Windows PowerShell
5.1. New native fixtures cover empty/abc/binary multi-buffer parity against
Python hashlib, bracketed literal and relative paths, same-length corruption,
directory/missing/exclusive lock refusal and handle release. All 10 original
Windows packaging fixtures remain mandatory. The new fixtures are NOT_RUN
in the Linux cloud scratch executor.

A separate source review identified a deterministic private-harness error:
the strict release verifier requires a GGUF CLI, and the old harness invoked
it first on a DLL-only staging directory and next on intentionally ffi-only
archives. The strict release verifier is unchanged. The new SDK-only verifier
retains its complete signed runtime manifest/architecture/version and hash
checks, separately requires the expected commit, Windows x64 and ffi-only
CLI startup, and is always labelled DEV ONLY. The official runtime stager is
unchanged and its parent pwsh cmdlet preflight is retained explicitly. A
source contract checks the complete manifest verification block's equality
except the SHA primitive. The portable release producer step and release
workflow remain unchanged. Python wheel receipt uses stdlib streaming SHA256
rather than the optional cmdlet, with no change to the wheel consumer gate.

Local scratch verification: 3/3 new source contract tests and 6/6 injected
guard mutations rejected, plus 3/3 child env, 13/13 archive and 5/5 Python
source tests. Workflow structure and shell extraction syntax pass. No native
PowerShell run, release/ABI acceptance, source merge, or extra allocation.
This candidate is prepared only on a distinct non-triggering branch.
