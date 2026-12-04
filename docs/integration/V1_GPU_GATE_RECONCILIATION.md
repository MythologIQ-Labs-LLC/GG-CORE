# GPU qualification gate reconciliation (#224)

Base source: `6bea110732e2b0bb5756f65114d1a2a51a2a87e8`. Historical PR head: `8052f4eb39bafdab07c8a342eaeec4f2ad0eab28`.
This restores two missing source-evidence gates without modifying protected main
or admitting any production or native qualification.

- Restore the Linux/Windows model-free CUDA qualification contract workflow.
  Keep the historical exact push branch and path-scoped PR trigger; also track
  the extracted shared GPU receipt parser and its tests, and native test sources
  consumed by the existing gate. Explicitly load all three test modules so
  missing suites cannot masquerade as successful empty discovery.
- Restore the original locked llama.cpp CUDA/Metal metadata-only job within
  the existing main-scoped Rust workflow. No native CUDA/Metal build is implied.
- Both workflows retain read-only permissions; the restored contract checkout
  does not persist credentials. Neither workflow triggers on this staging push.

## Acceptance and remaining obligations

Run the three Python test modules from scripts/qualification, and locked
metadata with gguf-cuda,gguf-metal on an authorized executor. Verify the actual
workflow jobs after protected integration, including failure on missing modules.
These are model-free source controls, not native/installed support evidence.
Native CUDA offline gate, hidden-device, pre-weight and multi-device acceptance,
Metal, CPU/GPU parity disposition, attributed VRAM, API compatibility and final
release authority remain outstanding under #154, #112 and #161. Do not close the
GPU issues on source evidence. Historical #224 source deltas require reconciliation
before its PR may be retired as superseded. No CI allocation authorized by this
commit. Hosted tests and Cargo metadata NOT RUN at authoring.

## Marker attribution correction

Required evidence markers must be unique and emitted during their designated
native test, not an unrelated fixture or another passing case. A baseline
wrong-owner receipt passed the old shared parser. Local shared-parser tests
on the corrected source pass 7/7, including wrong-owner and incomplete owner
contract negatives. Native and hidden-device gate callers and their synthetic
regressions are updated; full caller suites and native execution remain NOT RUN.
