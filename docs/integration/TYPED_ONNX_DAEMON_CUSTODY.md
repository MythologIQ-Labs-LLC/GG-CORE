# Installed typed ONNX: fixture custody and direct daemon contract (#171)

This is qualification machinery, not a runtime change or evidence that a new
native artifact has passed. It extends the acceptance custody candidate
`b15d0285e075407e0e651d7ed5282594d4ad0bda` without modifying
the convergence branch, release source, workflows, or release artifacts.

## Operator-staged, pinned inputs

The existing `scripts/qualification/typed_onnx_packaged_acceptance.py` spec
contains the exact source commit, executable path and SHA-256, and an entry
for each of embedding and classification with id, revision, license and
stage-relative model, tokenizer and manifest paths and SHA-256 digests.
Use canonical forward-slash relative paths from the stage. Each model needs
the actual sibling `tokenizer.json`; the selected manifest is
`<filename>.manifest.json` when present, otherwise `manifest.json`.
A present invalid dedicated manifest is not a reason to fall back.
The manifest must describe the pinned model bytes and size, the ONNX
architecture, the requested ID, license, and its single task capability.
The classifier requires label indices NEGATIVE then POSITIVE. This is the
qualification fixture contract, not a restriction on general model aliases.
Shards, ambiguous JSON, non-regular files and symlink aliases are refused.

The approved fixture profile is the MiniLM and DistilBERT bytes pinned in
the retained Windows workflow at
`609c629158555db7a711e60ed3205e51a4085edc`
(`.github/workflows/qual-v1-a-retained-windows.yml`). Both revisions,
licenses, model and tokenizer SHA-256, sizes and tokenizer Git blob IDs
must agree. Other pinned stages are marked `custom-staged` and cannot
satisfy `--require-approved-fixtures`. No fixture acquisition is performed.

Preflight checks the executable/package/fixture/spec pins, exact GG-CORE
version identity and required ONNX feature, then waits for the authenticated
listing to report the two exact model IDs, distinct handles and exclusive
task capabilities. After the owned daemon has been stopped, repeat the
spec, executable, selected fixture paths/hashes, package inventory and
profile checks. Any mismatch fails the receipt even if functional checks
completed. This is before/after custody, not a hostile concurrent-writer
containment proof; use a protected stage with sole authorized custody.
The receipt and optional log paths must be fresh. No automatic overwrite.

## Bounded direct daemon stress

Use the existing offline invocation, with `--stress --require-approved-fixtures`
for the historical approved profile. For Windows installed-package evidence
also supply the existing trusted `--installed-manifest` and
`--installed-manifest-sha256` arguments; otherwise custody is diagnostic.
No implicit build, workflow dispatch or release is authorized here.

The direct client sends length-prefixed V1 JSON over a local Unix socket
or Windows named pipe and verifies the handshake advertises
`typed_inference_v1`. It rejects invalid lengths, duplicate JSON keys,
non-finite numeric values, transport errors and wrong response identity.
Partial writes are completed before advancing. A watchdog bounds caller
waiting and prevents subsequent sends after timeout; an in-flight native
operation may remain blocked until the owned daemon closes. Failure requires
teardown, not replay or a fabricated refusal.

In addition to the existing CLI mixed load, batch boundary, five specific
CLI refusals, daemon batch limit and healthy/idle status checks, the new
mandatory stress controls exercise:

- 14 validly encoded requests refused by the daemon (empty, over-byte-limit
  ASCII/UTF-8, empty batch/item, 33 entries, zero/out-of-range deadline,
  both wrong tasks, absent model, unsupported classification batch, and
  single/batch injection). The current source maps the classification batch
  and injection errors to execution_failed; exact reasons remain mandatory.
- 6 malformed typed request shapes rejected by the decoder with 400 and
  serialization error, followed on that same authenticated session by valid
  embedding and classification calls. Transport loss is not a decoder refusal.
- Unit embeddings, semantic similarity order, exact ordered per-item parity
  with singleton requests for three texts (same model/backend/daemon), and
  both semantic labels with complete valid score sets.
- Anonymous embedding, classification and cancellation denied with 401
  and authentication reason.
- One pipelined 32-item embedding + cancel race with exactly one matched ACK
  and terminal, and one separate 1 ms deadline race. A matching explicit
  stop earns OBSERVED. A valid completion winning either race earns
  NOT_OBSERVED, never a retry and never active-stop proof.
- Unknown-cancel no-op and post-stop embedding/classification recovery.
- One bounded, authenticated two-connection foreign-cancel isolation attempt.
  The owner sends one 32-item embedding batch followed on the *same socket*
  by a cancel of an unrelated unused ID. Its exact false ACK is an ordering
  fence: the server has processed the original submission. Only then does
  a distinct authenticated session cancel the owner's request ID. Require
  exact false ACK. After that ACK, the owner sends one deliberately invalid
  empty-text request with the original ID. The owner must still get the
  original successful batch with exact ordered singleton parity. A specific
  duplicate-active-ID 409 proves the original remained active through the
  foreign cancel and earns OBSERVED. If the original completed before the
  witness, the duplicate is admitted but must yield the exact empty-text
  input-invalid refusal (no model work), earning NOT_OBSERVED. Either order
  of owner replies is accepted; an early terminal followed by 409 is a
  contradiction. Both sessions must recover with valid typed output. Any
  true foreign ACK, wrong frame/ID, changed output, transport error, or
  unrelated rejection fails. The helper uses one 150-second watchdog,
  stops subsequent writes after timeout, and does not retry or amplify the
  race. Native worker quiescence is not established by this wire witness.
  No prompt, vector, stderr, local path or token belongs in these verdicts.

A functional PASS does **not** imply observed stop controls or active
cross-connection isolation. Missing direct probes, active stop/isolation
observations and remaining limits are explicit in `not_proven`.
A false foreign ACK without a duplicate 409 witness is not active proof.
Direct-client tests are synthetic/mocked transport contract tests only; they cannot prove the producer emitted these responses in a
native run. Exact batch parity and 1e-5 norm use the same-model ONNX engine
test contract; no cross-backend or cross-platform numeric equivalence is
claimed.

## Remaining issue acceptance

Retain the earlier signed Windows candidate evidence at its own exact head.
Native installed proof is required for Windows CPU/CUDA v1 support, and
Linux/macOS only to the extent those platforms are later advertised. C,
Python and Rust consumers need independently checked pinned artifacts; the new cross-session
isolation witness still requires a native run that actually observes it.
Worker quiescence, long-run evidence, and actual
memory recovery (#137) remain outside this bounded functional harness.
No automatic promotion, closure, CI allocation, build or release.

## Source-level regression command

Run the focused Python qualification tests from a checkout (no models or
native daemon needed for these tests):

    python3 -B -I -m unittest discover -s scripts/qualification -p 'test_typed_onnx*.py'
    python3 -B -I -m unittest discover -s scripts/qualification -p 'test_raw_ipc.py'

The source-only synthetic tests do not substitute for a native acceptance
receipt, independent reviewer, or release gate.
