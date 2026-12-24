# #186 installed synthetic history replay

## Current v1.0.0 policy and evidence

The [owner decision on #186](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/186)
retains fail-closed screening. Textual roles and quotation marks confer no trust.
See the [CLI consumer contract](CLI_CHAT_TEMPLATES.md#conversation-history-and-refusal-recovery).
Independent acceptance remains open. The original incident remains unverified.

The current replay makes seven requests in each of unary and streaming mode.
Clean input and benign history must generate. Quoted high-severity history must
be refused, then benign history must generate immediately. The same refusal and
immediate recovery sequence follows for a spoofed role. A final clean request
must generate. Each refusal requires exit 1, the exact policy diagnostic and
no non-whitespace stdout. Recovery resubmits synthetic history. It does not
test persistence or the client's history store.

Use Python 3.11+ from the repository root with the matching qualification
scripts, including `daemon_json_contract.py` and `installed_runtime_pin.py`.
Use only an approved, immutable local installation. Stage the pinned Qwen
fixture under the CLI directory and supply its absolute path. Obtain both
hashes and the embedded build commit from trusted build records.

```sh
python scripts/qualification/history_replay.py --binary "$CLI" --model "$FIXTURE" \
  --binary-sha256 "$CLI_SHA256" --source "$BUILD_COMMIT" \
  --installed-manifest "$MANIFEST" --installed-manifest-sha256 "$MANIFEST_SHA256" \
  --receipt "$NEW_RECEIPT"
```

Omitting both manifest arguments yields `unqualified-diagnostic` custody.
A pinned receipt must show `pinned-installed-package` and all 14 expected
outcomes. Even a successful replay leaves release qualification false.
Preserve failed receipts and never disable screening to obtain a pass.

## Historical C2 baseline

Scoped test-only addition against C2 0e7504fe17513a4c0f5708ad4c891ef8240aa55a. No production scanner, protocol, policy, dependency, workflow or ledger change. This implements the missing synthetic installed replay, not a mitigation or closure of #186. Run only against operator-approved, isolated, local, immutable staged artifacts with the pinned Qwen2.5 fixture; no downloads. Model SHA and bytes are taken from the existing CUDA qualification fixture. Fresh private endpoint and random auth token; default security env (GG_CORE_SECURITY_INGRESS defaults to block, egress defaults to redact), no weakening. Unary and streaming each run clean input, benign flattened history, quoted historical assistant signature, spoofed role marker and post-refusal recovery. Require exact security refusal and no partial text, rather than any nonzero exit; successful cases must generate nonempty output. Receipt contains case labels and identity hashes only. Local unit harness 5/5 PASS (Python 3.11+); exact tested Git blobs 8564b5dc3253bc9b7670823d9c28f77d9ef17a50 / 47020a7d48f70789a7edf9b78e397cc48e49d33d. Real installed execution NOT RUN. Hash checks are not an immutable custody or signature attestation; rely on protected staging, and do not execute untrusted binaries. No claim of actual original incident reproduction, role-aware security exemption, output-quality proof, full containment, graceful termination or release qualification. No core policy changes. Scoped manual review: no secrets in command arguments/receipt; local-only IPC; bounded subprocess waits and cleanup; reject wrong errors and partial output; no shared integration changes. Independent review and actual native execution remain required.

From repo root:
    python scripts/qualification/history_replay.py --binary <absolute-staged-cli> --model <absolute-approved-fixture> --binary-sha256 <expected-sha256> --source <exact-build-commit> --receipt <new-protected-receipt-path>

A failed probe is evidence, not permission to disable screening. If the installed CLI's exact error envelope differs, inspect the authenticated reply and prove equivalent semantics before changing the expected diagnostic. Report exact source and binary, platform, policy and sanitized observations under #186. The original application incident remains unverified unless separately reproduced; any provenance-aware mitigation requires an owner-approved design.

## Hosted installed replay checkpoint (2026-12-06)

[Run 47577093284](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/47577093284), exact retained producer `bc0cebd3b714e42958bb61d71e8c281acc04de4e`, Qwen SHA256 `74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db`, passed 10/10 synthetic unary/streaming cases (receipt SHA256 `a8d08dcd0e8e3197ed8b1a6ebef41667d9488d7da247167e2dea5b830f974419`). Earlier NOT RUN statement above is historical. Clean/benign/recovery generate; quoted high-severity history and spoofed role markers are refused. Original incident is not reproduced and false-positive mitigation is not established. Historical proposal before D3 approval and independent review: retain fail-closed flat-text handling; never trust textual role markers, and require authenticated versioned provenance for any future role-sensitive screening. No runtime policy change, exemption or #186 closure is implied.
