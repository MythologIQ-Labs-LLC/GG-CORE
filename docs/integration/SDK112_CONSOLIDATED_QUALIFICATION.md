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
