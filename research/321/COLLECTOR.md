# #321: authenticated paired-panel collection (research only)

This is an additive, standard-library Python collector for the existing
synthetic panel/custody scripts. It operates on an **already running, owned,
isolated development daemon** with exactly one ready GGUF model, using V1
authenticated IPC over a local Unix-domain socket or Windows named pipe. It
does not download, load, evict, reset, switch, or warm up a model, initiate
network inference, or release anything. No production endpoint or consumer
data is an authorized input. The Windows transport is implemented but not
natively qualified; it uses the same V1 frames and custody logic.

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

On Windows supply the explicitly owned development pipe instead, e.g. in
PowerShell (holding the same input pins and using a literal local pipe name):

```powershell
python research/321/paired_collect.py `
  --panel panel.json --panel-sha256 $env:PANEL_SHA `
  --profile profile.json --profile-sha256 $env:PROFILE_SHA `
  --plan plan.json --plan-sha256 $env:PLAN_SHA `
  --settings settings.json --settings-sha256 $env:SETTINGS_SHA `
  --endpoint '\\.\pipe\owned-dev' --out new-collection --execute
```

The endpoint must be exactly the local `\\.\pipe\<simple-name>` namespace
with an ASCII alphanumeric leading character and up to 128 alphanumeric,
dot, underscore or hyphen characters total. Remote UNC pipes, aliases,
additional separators and device paths are refused. The broker opens one
duplex handle, with security quality-of-service limited to identification
rather than impersonation. This does **not** attest the server's identity;
the operator must establish endpoint ownership and restrict its DACL. The
token is not passed via command line or inherited as an environment variable
by the broker. It flows through the private broker channel only as part of
the handshake. Broker stderr and raw error strings are not retained.

The broker subprocess owns the synchronous Windows handle; the calling
process supervises one serial command at a time with the existing monotonic
open/frame deadlines. Blocking reads, writes and connection attempts are
cancelled by terminating the **client broker**, never the daemon. Failures
poison the stream; no automatic retry or reconnect is attempted. The Windows
worker monitors the parent's process handle so an exited parent does not
leave a blocked broker behind. Process-launch overhead consumes the connect
budget; an OS-level process creation stall is not independently preemptible.
Bounded cleanup can add up to two seconds after an I/O deadline. Collection
latency includes the broker's process-relay overhead on Windows and is not
a native compute measurement; do not combine cohorts across transport types.

The output directory must not exist and must be under an operator-controlled
parent; Windows inherits ACLs from that parent rather than attesting privacy
from the numeric directory mode. Invalid pins, a plan with context overflow,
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

- `collection.json`: settings/plan pins, actual client transport and collection limitations.
- Each `*.observation.json`: tag, request ID, planned cache label, observed
  pre-request roster, prompt digest. Its digest binds the corresponding
  capture, **not** an assertion that the native cache is cold or warm.
- Each `*.capture.json`: retained sanitized text, client monotonic times,
  normalized clean terminal usage or stable failure marker. The legacy
  custody `first_byte_ns` field records the first nonempty sanitized text
  frame received, not wire first byte or backend TTFT.
- Each `*.exchange.json`: request ID, frame count, accepted terminal usage
  when present, and whether the post-request roster check matched, was not
  attempted, or was unverified. This is a client declaration, not native identity
  attestation. Handshake secrets and raw daemon error strings are not logged.
- `captures.json` and `report.json`: compatible custody bundle and descriptive
  analysis; `result.json` pins the bundle and records observed/scheduled cells.
  The report also identifies the client transport.
- `receipt-index.json`: written last, a bounded exact filename/byte-size/SHA-256
  index of all four root objects and each completed per-cell file triplet.
  Its raw-byte digest is printed at collection completion (including a stopped
  but sealed campaign). A partial write or changed file during sealing leaves
  no valid index.
  Report cache cohorts are planned labels only. Synthetic answers are scored,
  not model capability or cache efficacy. Native prefill, peak working set,
  native TTFT, KV residency and external comparator remain unobserved.

## Independent receipt verification

Archive the collector output and its printed receipt index SHA-256 through an
independent custody record, along with the four original raw-byte input pins.
Do not accept an index digest from a directory that is being examined for
tampering. On a quiescent, operator-owned evidence copy, run:

```sh
python research/321/collection_receipts.py \
  --panel panel.json --panel-sha256 "$PANEL_SHA" \
  --profile profile.json --profile-sha256 "$PROFILE_SHA" \
  --plan plan.json --plan-sha256 "$PLAN_SHA" \
  --settings settings.json --settings-sha256 "$SETTINGS_SHA" \
  --collection archived-collection --index-sha256 "$INDEPENDENT_INDEX_SHA"
```

The verifier requires every indexed raw file to match its exact byte digest and
size, rejects unknown/orphan/linked files and an invalid or missing seal, checks
the serial plan prefix, validates the request wire identity, pinned prompt,
roster, planned cache label and terminal usage across the per-cell files,
recomputes the report and checks the result against the observed prefix. It
also rejects unsupported native phase/memory claims even if internally
consistent and rehashed. The index is bounded to 512 cells and 128 MiB total
evidence, with no arbitrary child paths or recursive file reads. Verification
reads each file once into its bounded snapshot; the directory is not an
authenticated or immutable filesystem, and parent-path ownership remains an
operator prerequisite.

An integrity-verified complete collection exits 0; an integrity-verified
stopped collection exits 2 with all missing cells visible; invalid or unsealed
input exits 1. Every report remains HOLD, including a complete verified
synthetic campaign. A verifiable index is not cryptographic proof of who
collected the evidence or that the native cache state, runtime, host or model
were attested. Older collector directories without the new index and
post-roster field are deliberately not accepted as new receipts, and the
legacy standalone custody-bundle checker remains a metadata-only screen. Never
synthesize an index after the fact to imply independently witnessed custody.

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
test runs only when the environment permits socket creation. The broker tests
run actual isolated child processes and private stdio pipes; an injected
synthetic byte stream verifies exact forwarding, partial I/O, deadlines,
termination and a complete V1 collection. The Windows-only smoke creates
an actual test-owned named-pipe server and runs a byte round trip via the
production client broker. It is skipped off Windows and must pass on a
Windows host before a native transport claim. These tests do not run GG-CORE
or execute a model. They cover pinned preflight, roster drift,
auth refusal, malformed and mismatched frames, output cap, credential echo,
missing usage, token mismatch, cancellation, disconnect/deadline, capture
custody, and no retry. This is research tooling only; no source promotion.

## Evidence file custody hardening — 2027-01-02

This isolated research successor does not change IPC, collection scheduling,
model execution, report schemas, receipt-index hashes, acceptance or release
gates. Exact parent `11eed6aad03e698ed039f2e3af47b4f8f206978e`. Both the
previous pinned-input reader and per-file collection reader accepted a
synthetic external hard link with exactly the pinned bytes. This was
reproduced without any private data or host daemon.

The shared `evidence_io.py` reader now:

- Rejects symlinks/reparse points (including parent components), multi-linked
  regular files, unavailable file identities, unsafe basenames, parent
  traversal, device/stream aliases and non-local Windows path namespaces.
  Use ordinary local drive paths on Windows, not UNC or extended-device
  paths; evidence files need one link and observable file IDs.
- On platforms with the requisite POSIX primitives, opens directory
  components with no-follow flags, holds one directory descriptor for the
  entire seal or verifier snapshot, scans and opens children relative to
  that descriptor, and uses nonblocking/no-follow file opens. A raced FIFO,
  symlink, hard link or replaced directory must not yield payload bytes.
- Checks ordinary type, identity, link count, size, modification and change
  metadata before/open/after each bounded read; checks original raw pins as
  before. At seal/snapshot completion, rechecks the roster and every read
  file's observed metadata so an earlier-read entry replaced under the same
  name cannot silently pass at the final check. No automatic retry.
- On hosts without descriptor-relative scanning/open (including Windows),
  checks every path component and its identity around path-based opens,
  with regular-file checks before reading. This fallback is **NOT a
  race-free containment primitive**; the existing operator-owned,
  access-controlled local evidence directory/parent requirement remains.
  Windows actual filesystem and named-pipe qualification are NOT_RUN.
  Unavailable file identity fails closed; some filesystems may be unsupported.

The verification is a bounded in-memory snapshot of the bytes read from the
authorized file set; it is not an atomic filesystem snapshot, post-verification
immutability, proof against a privileged hostile host, evidence attestation,
or an authorization to read arbitrary paths. The collector's existing
exclusive path-based writer is unchanged and still depends on controlled
parent ownership/ACLs. Independent external SHA-256 pins remain mandatory.

Model-free cloud Linux verification, Python 3.12.16:
84 discovered, 82 passed, 2 platform skips (executor-denied addressable
AF_UNIX socket and native Windows named-pipe round-trip). 15 new adversarial
tests with actual ordinary files, hard links, symlinks, a raced FIFO, an
in-place change, parent/path replacement before or during open, a same-bytes
replacement after an earlier snapshot read, late link creation, roster drift,
and portable fallback plus simulated reparse/unknown-identity checks.
Seven isolated guard-removal mutations were rejected (allow hard links,
remove nonblocking open, remove no-follow, ignore read metadata drift,
ignore replaced directory, skip final file readback, skip final seal roster).
Python compileall passed. Existing synthetic complete/stopped V1 collections
and unchanged receipt schemas pass; no model, daemon, Windows native test,
new hosted qualification or external comparator run.

See [EXTERNAL_EVAL.md](EXTERNAL_EVAL.md) for the synthetic-only blinded external-score exchange.
