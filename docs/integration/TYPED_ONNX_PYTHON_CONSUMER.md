# Standalone installed Python typed-ONNX consumer (#171)

This deliberately separate qualification probe complements the packaged
CLI/raw-IPC gate. It exercises the public **embedded** Python Runtime and
Session APIs; it is not an IPC authentication, sandbox, Rust consumer, C
ABI or physical-memory reclamation test. There is no runtime/source policy
change, implicit build, dependency download or CI allocation.

The historical Windows SDK run 47686969532 built and installed its wheel
but failed when pytest emitted a 65,537-character parameter into
`PYTEST_CURRENT_TEST` on Windows. That failure remains attached to its
exact artifact; the new standalone probe has no pytest dependency, no
skip path, and no long parameterized test identifier.

## Future authorized native campaign only

Use an independently staged, disposable, trusted Python virtual environment
outside the source checkout. Build or retain the exact ONNX-enabled wheel
under the separately authorized producer workflow. Record its source commit,
package version and wheel SHA-256 from producer evidence. Keep that build
evidence independently; the probe cannot derive a Git source commit from a
wheel. Keep the wheel artifact itself, model stage, spec, and venv unchanged
during the probe.

Use the previously approved MiniLM/DistilBERT model and tokenizer bytes.
The strict stage spec is the existing
`typed_onnx_packaged_acceptance.py` specification: source commit, pinned
CLI binary, and both models, tokenizers and selected runtime manifests,
including exact revision/size/hash/labels. For the embedded consumer,
**use distinct ONNX file stems that exactly match the two spec model IDs**
(e.g. `minilm.onnx` and `distilbert-sst2.onnx`), not two copies of
`model.onnx`. The dedicated manifest must match the actual basename.

A future authorized operator can install the approved pinned wheel (no
dependencies acquired automatically; no bytecode compiled by pip):

    <venv-python> -I -B -m pip install --no-index --no-deps --no-compile <retained-wheel>

From outside the checkout, run the exact qualification script from a
trusted research checkout with a supervisor enforcing a finite whole-process
timeout (no retry). Clear ambient `CORE_AUTH_TOKEN` / `GG_CORE_*` overrides;
do not weaken existing containment or admission constraints:

    <venv-python> -I -B <qualified-path>/typed_onnx_python_consumer.py \
      --stage <protected-stage> --spec <stage-spec> --spec-sha256 <independent-spec-pin> \
      --wheel <retained-wheel> --wheel-sha256 <producer-wheel-pin> \
      --wheel-source-commit <producer-claim> --expected-version <producer-version> \
      --receipt <fresh-output-outside-stage-and-venv>

The CLI is pinned as part of the shared stage specification, but this probe
does not execute it or prove its version. The wheel source claim must match
the spec and be independently substantiated by the retained build record.
Do not manufacture that record from the probe itself.

## Applied controls

- Exact wheel SHA-256, bounded ZIP roster/expanded sizes, canonical file
  names, no alias or special entries, one native extension, one metadata
  directory. Byte-match every installed `gg_core/` and optional
  `gg_core.libs/` file to the wheel before import and after workload. Extra
  bytecode, missing files, or changed bytes fail. Distribution metadata is
  not scanned as executable package content; the wheel digest includes it.
- Require an isolated, no-bytecode venv and a non-shadowed `gg_core`
  import whose actual native extension loader/path matches the pinned
  installed file. Both module and Runtime versions must match expectation.
  This is bounded package custody, not a guarantee about all host DLL/SO
  dependencies or concurrent writers. A trusted exclusive stage/venv and
  normal package/sandbox qualification still matter.
- Check two distinct real loaded handles, 384-dimensional normalized
  singleton embeddings, comparative semantic order, correct list/tuple
  batch order and 32-item boundary, and both semantic classification labels
  with complete ordered finite scores. Use the same-model tolerance as the
  direct daemon gate; not a cross-device parity claim.
- Require ten source-specific typed errors, four specific type validation
  errors, and two security-policy refusals; no generic exception counts as
  a requested refusal. Exercise valid post-refusal recovery. Unload both,
  verify empty registry and two stale-model refusals, reload once, repeat
  positive results, then unload again. Registry count is not physical
  reclamation. Native deadlines have a per-call budget but this is not
  active cancellation or long-run proof.
- Re-read stage spec, fixture/CLI pins, exact wheel and installed inventory
  after work. Exclusive receipt production never overwrites an existing
  file or writes inside stage/venv. Record only status, hashes, package
  count, version/source claim, bounded check names and stable error codes;
  no text, vectors, tokens, local paths or native exception strings.

## Model-free verification

    python -B -m unittest discover -s scripts/qualification -p 'test_typed_onnx_python_consumer.py'

Unit tests create fake ZIP bytes and fake SDK API responses and exercise the
same production validation logic; they do not import or execute the fake
wheel. A synthetic PASS is not evidence that real ONNX inference works.
Native installed consumer, source-to-wheel build attestation, independent
acceptance, applicable C/Rust consumers, authenticated IPC, cancellation,
and actual memory recovery remain required. No hidden local testing request
or release authorization is made by this runbook.
