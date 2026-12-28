# #321: authenticated paired-panel collection (research only)

This is an additive, standard-library Python collector for the existing
synthetic panel/custody scripts. It operates on an **already running, owned,
isolated development daemon** with exactly one ready GGUF model, using V1
authenticated local Unix-domain IPC. It does not download, load, evict, reset,
switch, or warm up a model, initiate network inference, or release anything.
Windows named-pipe transport is not implemented. No production endpoint or
consumer data is an authorized input.

## Inputs and execution

Create the exact synthetic panel and profile as in PAIRED_CUSTODY.md. Before
creating the plan, save the settings object below as a JSON file and set the
profile's `settings_sha256` to the SHA-256 of its actual bytes. Substitute the
operator-established model ID, handle and deadline. Sampling fields are fixed:
temperature 0, top_p 1, top_k 1, streaming enabled, and max_tokens equals the
profile's output limit. The collector renders the single panel user message's
content directly as the V1 prompt; no chat template is inserted by the client.
Use tokenizer accepted counts for precisely that rendering. Other profile pins
identify external evidence supplied by the operator; the IPC roster does not
attest the runtime binary, host, tokenizer or model artifact digest.

```json
{
  "schema": "gg-core-321-collector-settings-v1",
  "model_id": "owned-development-model",
  "handle_id": 71,
  "timeout_ms": 30000,
  "rendering": "single-user-content",
  "sampling": "greedy",
  "cache_condition": "planned-only-not-observed"
}
```

Generate the exact plan using `paired_custody.py plan` and hash the four input
files independently. Explicitly authorize synthetic inference via
`--execute` and provision the token through CORE_AUTH_TOKEN (not a command
line argument):

```sh
python research/321/paired_collect.py \
  --panel panel.json --panel-sha256 "$PANEL_SHA" \
  --profile profile.json --profile-sha256 "$PROFILE_SHA" \
  --plan plan.json --plan-sha256 "$PLAN_SHA" \
  --settings settings.json --settings-sha256 "$SETTINGS_SHA" \
  --endpoint /absolute/owned/dev.sock --out new-collection --execute
```

The directory must not exist. Invalid pins, a plan with context overflow,
invalid settings, a campaign exceeding 512 cells, or request-ID collisions
fail before connecting. Each cell retains at most 8 KiB of UTF-8 text so a
maximal campaign remains within the existing 32 MiB capture bundle reader
limit (including JSON escaping and record overhead). The client
authenticates once, checks the model roster before each request and after a
clean terminal, and submits serial requests in the exact predeclared order.
Each reply is bounded strict UTF-8 JSON with duplicate/nonfinite rejection and
a monotonic deadline. Frames must match the request ID and sanitized token
contract. Failure, custody drift, missing clean terminal usage or accepted
token mismatch stops the campaign; there is no automatic retry. Incomplete
cells remain visible. An interrupted process may leave per-cell files without
a complete index; do not treat such a directory as a completed campaign.

## Evidence boundaries

- `collection.json`: settings/plan pins and collection limitations.
- Each `*.observation.json`: tag, request ID, planned cache label, observed
  pre-request roster, prompt digest. Its digest binds the corresponding
  capture, **not** an assertion that the native cache is cold or warm.
- Each `*.capture.json`: retained sanitized text, client monotonic times,
  normalized clean terminal usage or stable failure marker. The legacy
  custody `first_byte_ns` field records the first nonempty sanitized text
  frame received, not wire first byte or backend TTFT.
- Each `*.exchange.json`: request ID, frame count, accepted terminal usage
  when present. Handshake secrets and raw daemon error strings are not logged.
- `captures.json` and `report.json`: compatible custody bundle and descriptive
  analysis; `result.json` pins the bundle and records observed/scheduled cells.
  Report cache cohorts are planned labels only. Synthetic answers are scored,
  not model capability or cache efficacy. Native prefill, peak working set,
  native TTFT, KV residency and external comparator remain unobserved.

Exit 0 means the scheduled collection completed, **not** that qualification
passed; exit 2 means a stopped campaign. The report always remains HOLD. Exit
1 indicates input/custody failure. The external comparator, native cache
evidence, verified runtime/model/host identity, real-model performance and
independent acceptance remain mandatory.

## Model-free regression

```sh
cd research/321
python -m unittest discover -v
```

The tests use real local socketpair streams with fragmented V1 frames and an
injected connection seam; the separate addressable Unix socket connection
test runs only when the environment permits socket creation. These tests do
not run GG-CORE or execute a model. They cover pinned preflight, roster drift,
auth refusal, malformed and mismatched frames, output cap, credential echo,
missing usage, token mismatch, cancellation, disconnect/deadline, capture
custody, and no retry. This is research tooling only; no source promotion.
