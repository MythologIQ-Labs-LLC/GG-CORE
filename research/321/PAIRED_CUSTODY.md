# #321: synthetic paired context-custody prerequisite

**Scope:** post-v1.0.0 research. This offline tool plans a model-free synthetic
panel and validates a subsequently supplied capture index. It does not launch
a model or an external provider, start a benchmark process, change runtime
configuration, or approve evidence/release. A successful check is a metadata
screen, NOT performance qualification, consumer parity, or issue closure.

## Plan

1. Use panel.py to create the deterministic synthetic ledger panel (not
   production prompts). Store the exact panel file and its SHA-256 through
   independent evidence custody.
2. Prepare a profile JSON with exactly the following fields (see the test
   factory in test_paired_custody.py for an explicitly synthetic example):
   schema (gg-core-321-profile-v1), classification (SYNTHETIC or DEV-RUN),
   source_commit (40 lowercase hex Git revision), runtime_manifest_sha256,
   model_manifest_sha256, tokenizer_sha256, host_manifest_sha256,
   settings_sha256, security_profile_sha256, cache_policy_sha256, context_limit,
   output_limit, admission_slots (exactly 1), reps, accepted_counts.
   The seven manifest/policy pins are lowercase 64-hex SHA-256. Counts are
   keyed by each generated case_sha256, with exactly full and selected
   positive-integer counts for the actual rendered/tokenized messages.
   Do not substitute character estimates for those counts. A future collector
   must supply the profile using its actual renderer and pinned tokenizer.
3. Plan from independent raw-byte SHA-256 pins, retaining even context-blocked
   cells instead of changing workload or silently excluding them.

```sh
python3 -B research/321/paired_custody.py plan \
  --panel panel.json --panel-sha256 "$PANEL_SHA" \
  --profile profile.json --profile-sha256 "$PROFILE_SHA" > plan.json
```

The plan assigns stable request tags and canonical message digests, requests
cold then warm within each arm, alternates arm order by case/repetition,
and preserves the complete grid before execution. Planned order is not proof
of cache state or valid runtime identity. If a context overflows, the plan
exits 2, exposes the blocked cell, and retains its expected schedule.

## Validate caller-provided capture evidence

The original metadata prerequisite accepts a caller-provided
gg-core-321-captures-v1 JSON object with
schema, plan_sha256, and ordered captures. Every capture has exactly the
fields documented by CAPTURE in paired_custody.py. It binds the request to the
plan tag, message digest, same profile and explicit cache evidence; records
monotonic client start, first-byte and end timestamps; preserves text with
its SHA-256 and truncation/exit/failure declarations; and retains one
sanitized stderr terminal receipt matching the existing CLI format:

```text
gg-core-stream:<32-hex-request-tag>:{"prompt_tokens":123,"completion_tokens":1,"finish_reason":"stop"}
```

Only valid successful tagged terminal counts can qualify an observed answer.
Actual accepted-token mismatch and declared truncation are errors, even if
stdout looks right. Unsupported or unattributable native measurements must
remain null. Native prefill requires explicit serial-attribution declaration,
before/after counter snapshots and phase evidence SHA; measured peak working
set requires an explicit evidence SHA. A mid-stream working-set sample is
not a measured peak and must not be described as one. The existing benchmark
client's first observed stdout byte is reported as a client metric, not
native TTFT or KV residency.

```sh
python3 -B research/321/paired_custody.py check \
  --panel panel.json --panel-sha256 "$PANEL_SHA" \
  --profile profile.json --profile-sha256 "$PROFILE_SHA" \
  --plan plan.json --plan-sha256 "$PLAN_SHA" \
  --captures captures.json --captures-sha256 "$CAPTURES_SHA" > report.json
```

All pins above must come from an independently maintained custody record
rather than be accepted from the submitted bundle. The checker rejects
nonmatching raw files, altered panels/plans, duplicate JSON keys, unknown or
duplicate tags, wrong order/overlapping request clocks, reused cache-evidence
digest, malformed terminal, tampered stdout and invalid counter values.
Missing, length-limited, failed and unsupported evidence remain visible.
Exit 0 means complete, clean metadata screen; 2 means incomplete, failed,
unmeasured or context-blocked; 1 means invalid/unpinned input. All reports are
HOLD regardless of return code.

The oracle requires one exact number-only answer and successful stop; an
integer substring, ambiguous output, failed reply, or length-limited reply
does not count. Conservative case correctness comparison needs both arms'
complete repetition sets. Paired metrics only use the exact same
case/cache/repetition successful-stop observations, then median case
differences for descriptive sign tests; unpaired observations are reported,
never substituted. Cache groups are always planned labels, never observed
cache state; both the standalone report and custody report explicitly label
them as such. These statistics are synthetic descriptions, not parity
tests or sufficient statistical evidence for consumer approval.

For a collection made by the authenticated client, use the full-directory
receipt verifier documented in COLLECTOR.md. That verifier checks file bytes
and cross-file consistency rather than trusting per-cell digest declarations.
The submitted profile, cache/phase/sample digest declarations, and timestamps
are not verified against underlying native files or an attested host by this
tool. Independent custody of native evidence, a genuine consumer-approved
matched panel and an external comparator remain absent. No native TTFT/KV
residency, provider/model run, actual accepted-token or timing observation,
peak-memory qualification, or release claim is established by the synthetic
tests.

## Model-free verification

```sh
python3 -B -I -m unittest discover -s research/321 -p 'test_*.py'
```

Use isolated research only; do not add this to the product CI or integration
branch as a product release gate.

**Input file boundary update (2027-01-02):** pinned panel/profile/plan/capture
and collector settings reads now use the shared bounded evidence reader.
Use ordinary single-link local files and ordinary parent directories, with
no parent traversal, symlink/reparse/UNC/device paths or unavailable file IDs.
The POSIX descriptor-relative path anchors directory traversal; on Windows
the fallback performs before/open/after metadata and component checks and
still requires operator-owned ACLs. See the evidence custody hardening
section in [COLLECTOR.md](COLLECTOR.md). No native or independent acceptance
is implied by these checks.
