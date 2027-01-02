# Synthetic external evaluator handoff (#321)

This is an offline research prerequisite, not a native model trial or independent
comparison. It uses only the exact deterministic synthetic ledger panel already
validated by the collector. There is no network transport or adapter to an
actual evaluator, and no permission to export arbitrary user/model data.

## Exchange contract

1. Retain the four original input SHA-256 pins and the sealed collection index
   pin separately from untrusted evidence. Generate a fresh private random 32-byte
   salt per exchange; store it as exactly 64 lowercase hexadecimal ASCII bytes
   (no newline), in a private, single-link file. Retain its raw SHA-256 separately.
   Do not transmit the salt or reuse it across exchanges.
2. Run `python external_eval.py export` with the four ordinary collector input
   path/pin pairs, `--collection PATH --index-sha256 SHA` and
   `--blind-salt-file PATH --blind-salt-sha256 SHA`. Redirect stdout to
   a new file in a private directory outside the sealed collection. Output is
   canonical UTF-8 JSON without a trailing newline; a nonzero exit is invalid.
   Retain the raw SHA-256 of this handoff. The program opens the collection only
   once, validates every receipt and derives items from those same in-memory bytes.
3. Review the resulting minimal synthetic artifact before any separately
   authorized transmission. It contains an opaque HMAC ID, gold synthetic number,
   response type, and observed number only when in [11,998]. It contains no raw
   prompt/response, credentials, arm, cache label, case identifier, timing or host
   metadata. IDs conceal the original schedule and are sorted independently of
   the schedule; this is not anonymity, and repeated gold/observed values can
   reveal correlations. The fixed rubric is defined in `external_eval.RUBRIC`.
4. An evaluator may independently return canonical JSON for its manifest:
   `schema: gg-core-321-evaluator-manifest-v1`, `classification` equal to
   `EXTERNAL_DECLARED` (or `SYNTHETIC_TEST_FIXTURE` for test fixtures only),
   `evaluator_source_sha256`, `configuration_sha256`, `rubric_sha256`.
   The manifest is a declaration, not an attestation. It also returns
   `schema: gg-core-321-external-scores-v1`, `handoff_sha256`,
   `evaluator_manifest_sha256`, `rubric_sha256`, and `verdicts`, a list of
   exact `{evaluation_id, verdict}` objects. Verdicts are `correct` for NUMBER
   equal to gold; `incorrect` for every other eligible response; or `unscored`
   for abstention. The verifier rejects contradictions to the deterministic
   rubric, rather than pretending to independently judge open-ended outputs.
5. Retain both returned raw file SHA-256 pins independently. Use the same input
   arguments and salt with `python external_eval.py check` plus
   `--handoff PATH --handoff-sha256 SHA --manifest PATH --manifest-sha256 SHA
   --scores PATH --scores-sha256 SHA`. Exact canonical bytes, bindings,
   and unique valid IDs are required. No ineligible cell can acquire a score.
   Missing and unscored results stay in the scheduled denominator. Pair summaries
   are descriptive, with unmatched counts at repetition and complete-case levels.
   A case is correct only when all its repetitions score correct; a case with an
   incomplete repetition is unmatched, not automatically incorrect.

Check exits 0 for complete score coverage (including legitimately incorrect
answers), 2 for incomplete/stopped coverage, 1 for invalid input. Export exits
0 for a valid handoff even when no cells are eligible; check still reports
incomplete in that situation. All reports retain HOLD, unobserved planned cache
conditions, NOT_ATTESTED native identity, NOT_INDEPENDENTLY_QUALIFIED comparator,
and false release/evidence attestation flags. Digests authenticate no person,
external scorer, host, model, or actual token counts. Even a complete supplied
receipt cannot establish independence, practical benefit, or close #321 alone.

## Verification

From this directory run `python -m unittest discover -v`. The new suite drives
the existing real collector against a synthetic peer; it exercises raw pins,
opaque IDs and private salt, exact artifact bindings, duplicate/unknown IDs,
rubric contradictions, missing/abstained and failed cells, redaction, length
limits, paired joins, fixture/external declaration distinctions, and CLI exits.
No actual evaluator service, model, GPU, or native qualification is invoked.
