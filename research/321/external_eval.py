"""Offline synthetic-only blinded score exchange. No external calls or native attestation."""
import argparse
from collections import Counter
import hashlib
import hmac
from pathlib import Path
import sys

import collection_receipts as receipts
import paired_custody as c
import paired_report as paired

RUBRIC = {"schema": "gg-core-321-synthetic-numeric-rubric-v1",
          "correct": "NUMBER equal to expected_number", "incorrect": "all other eligible responses",
          "unscored": "explicit abstention", "domain": [11, 998]}
RUBRIC_SHA = c.hash_bytes(c.canonical(RUBRIC))
HANDOFF = "gg-core-321-external-handoff-v1"
MANIFEST = "gg-core-321-evaluator-manifest-v1"
SCORES = "gg-core-321-external-scores-v1"
CLASSES = ("SYNTHETIC_TEST_FIXTURE", "EXTERNAL_DECLARED")
MARKS = ("correct", "incorrect", "unscored")
ELIGIBILITY = ("ELIGIBLE", "NOT_COLLECTED", "FAILED", "CONTEXT_MISMATCH", "LENGTH_LIMITED")


def prepare(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha, root, index_sha, blind_salt):
    c.require(c.digest(blind_salt), "private 256-bit blinding salt required")
    verification, files = receipts.verified_snapshot(
        panel, ps, profile, fs, plan, plan_sha, spec, spec_sha, root, index_sha)
    caps = {cap["tag"]: cap for cap in receipts.strict(files["captures.json"])["captures"]}
    gold = {case["case_sha256"]: case["expected"] for case in panel["cases"]}
    items, slots = [], []
    for cell in plan["schedule"]:
        cap = caps.get(cell["tag"])
        eid = None
        if cap is None:
            state = "NOT_COLLECTED"
        elif cap["exit_code"] != 0:
            state = "FAILED"
        else:
            term = c.parse_terminal(cap["terminal_lines"], cell["tag"], profile["output_limit"])
            if term["prompt_tokens"] != cell["expected_prompt_tokens"] or cap["truncated"]:
                state = "CONTEXT_MISMATCH"
            elif term["finish_reason"] != "stop":
                state = "LENGTH_LIMITED"
            else:
                state = "ELIGIBLE"
                identity = [HANDOFF, ps, fs, plan_sha, spec_sha, index_sha, cell["tag"], cap["stdout_sha256"]]
                eid = hmac.new(bytes.fromhex(blind_salt), c.canonical(identity), hashlib.sha256).hexdigest()
                expected = gold[cell["case_sha256"]]
                c.require(c.integer(expected, 11, 998), "unexpected synthetic answer domain")
                observed = paired.answer(cap["stdout_text"])
                kind = ("NON_NUMERIC" if observed is None else
                        "NUMBER" if c.integer(observed, 11, 998) else "OUT_OF_DOMAIN")
                items.append({"evaluation_id": eid, "expected_number": expected,
                              "observed_number": observed if kind == "NUMBER" else None,
                              "response_kind": kind})
        slots.append((cell, state, eid))
    c.require(len({i["evaluation_id"] for i in items}) == len(items), "opaque identifier collision")
    handoff = {"schema": HANDOFF, "panel_kind": "DETERMINISTIC_SYNTHETIC_LEDGER_ONLY",
               "rubric_sha256": RUBRIC_SHA, "items": sorted(items, key=lambda i: i["evaluation_id"])}
    return handoff, slots, verification


def pinned_object(raw, pin):
    c.require(c.digest(pin) and c.hash_bytes(raw) == pin, "external artifact digest mismatch")
    return receipts.strict(raw)


def validate_scores(handoff, handoff_raw, handoff_sha, manifest_raw, manifest_sha, scores_raw, scores_sha):
    c.require(pinned_object(handoff_raw, handoff_sha) == handoff
              and handoff_raw == c.canonical(handoff), "handoff differs from verified collection")
    manifest = pinned_object(manifest_raw, manifest_sha)
    c.require(isinstance(manifest, dict) and set(manifest) ==
              {"schema", "classification", "evaluator_source_sha256", "configuration_sha256", "rubric_sha256"}
              and manifest["schema"] == MANIFEST and manifest["classification"] in CLASSES
              and manifest["rubric_sha256"] == RUBRIC_SHA
              and all(c.digest(manifest[k]) for k in ("evaluator_source_sha256", "configuration_sha256")),
              "invalid evaluator declaration")
    scores = pinned_object(scores_raw, scores_sha)
    c.require(isinstance(scores, dict) and set(scores) ==
              {"schema", "handoff_sha256", "evaluator_manifest_sha256", "rubric_sha256", "verdicts"}
              and scores["schema"] == SCORES and scores["handoff_sha256"] == handoff_sha
              and scores["evaluator_manifest_sha256"] == manifest_sha and scores["rubric_sha256"] == RUBRIC_SHA
              and isinstance(scores["verdicts"], list), "invalid or mismatched score receipt")
    items = {i["evaluation_id"]: i for i in handoff["items"]}
    c.require(len(scores["verdicts"]) <= len(items), "too many verdicts")
    marks = {}
    for row in scores["verdicts"]:
        c.require(isinstance(row, dict) and set(row) == {"evaluation_id", "verdict"}
                  and c.digest(row["evaluation_id"]) and row["verdict"] in MARKS,
                  "invalid verdict")
        eid, mark = row["evaluation_id"], row["verdict"]
        c.require(eid in items and eid not in marks, "unknown or duplicate evaluation ID")
        item = items[eid]
        # This is a deterministic synthetic rubric, not an external judgment oracle.
        correct = item["response_kind"] == "NUMBER" and item["observed_number"] == item["expected_number"]
        c.require(mark == "unscored" or (mark == "correct") == correct, "verdict contradicts numeric rubric")
        marks[eid] = mark
    return marks, manifest["classification"]


def pair_counts(pairs):
    tally = Counter({"both_correct": 0, "only_full": 0, "only_selected": 0,
                     "neither_correct": 0, "unmatched": 0})
    for a, b in pairs:
        if a not in MARKS[:2] or b not in MARKS[:2]:
            tally["unmatched"] += 1
        elif a == b == "correct":
            tally["both_correct"] += 1
        elif a == "correct":
            tally["only_full"] += 1
        elif b == "correct":
            tally["only_selected"] += 1
        else:
            tally["neither_correct"] += 1
    return dict(tally)


def summarize(slots, marks, verification, classification, pins):
    groups = {f"{a}/{k}": Counter({"scheduled": 0, **dict.fromkeys(ELIGIBILITY, 0),
                                   **dict.fromkeys((*MARKS, "missing"), 0)})
              for a in paired.ARMS for k in paired.CACHES}
    values = {}
    for cell, state, eid in slots:
        group = groups[f'{cell["arm"]}/{cell["cache"]}']
        group["scheduled"] += 1
        group[state] += 1
        mark = marks.get(eid, "missing") if state == "ELIGIBLE" else None
        if mark is not None:
            group[mark] += 1
        values[cell["case_sha256"], cell["cache"], cell["rep"], cell["arm"]] = mark
    cases = sorted({key[0] for key in values})
    reps = sorted({key[2] for key in values})
    pairs = {}
    for cache in paired.CACHES:
        def marks_for(case, arm):
            return [values[case, cache, rep, arm] for rep in reps]
        def case_mark(m):
            return ("correct" if all(v == "correct" for v in m) else "incorrect"
                    if all(v in MARKS[:2] for v in m) else None)
        pairs[cache] = {
            "repetitions": pair_counts((values[case, cache, rep, "full"], values[case, cache, rep, "selected"])
                                       for case in cases for rep in reps),
            "all_repetitions_per_case": pair_counts((case_mark(marks_for(case, "full")),
                                                      case_mark(marks_for(case, "selected"))) for case in cases)}
    complete = (verification["campaign_outcome"] == "complete"
                and all(g["scheduled"] == g["correct"] + g["incorrect"] for g in groups.values()))
    return {"schema": "gg-core-321-external-score-check-v1", "status": "HOLD",
            "receipt_index_sha256": verification["receipt_index_sha256"], **pins,
            "scheduled_cells": len(slots), "collection_outcome": verification["campaign_outcome"],
            "score_coverage": "COMPLETE" if complete else "INCOMPLETE",
            "by_arm_cache": {k: dict(v) for k, v in groups.items()}, "paired": pairs,
            "cache_conditions": receipts.CACHE, "native_identity": "NOT_ATTESTED",
            "external_comparator_receipt": ("SYNTHETIC_FIXTURE_ONLY" if classification == CLASSES[0]
                                            else "SUPPLIED_NOT_INDEPENDENTLY_ATTESTED"),
            "external_comparator": "NOT_INDEPENDENTLY_QUALIFIED",
            "evidence_attested": False, "release_authorized": False}


def check(handoff, slots, verification, handoff_raw, handoff_sha, manifest_raw,
          manifest_sha, scores_raw, scores_sha):
    marks, classification = validate_scores(handoff, handoff_raw, handoff_sha, manifest_raw,
                                             manifest_sha, scores_raw, scores_sha)
    return summarize(slots, marks, verification, classification,
                     {"handoff_sha256": handoff_sha, "evaluator_manifest_sha256": manifest_sha,
                      "scores_sha256": scores_sha})


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("export", "check"))
    for name in ("panel", "profile", "plan", "settings"):
        parser.add_argument("--"+name, type=Path, required=True)
        parser.add_argument("--"+name+"-sha256", required=True)
    parser.add_argument("--collection", type=Path, required=True)
    parser.add_argument("--index-sha256", required=True)
    # Salt is private, read from a pinned file rather than process arguments.
    parser.add_argument("--blind-salt-file", type=Path, required=True)
    parser.add_argument("--blind-salt-sha256", required=True)
    for name in ("handoff", "manifest", "scores"):
        parser.add_argument("--"+name, type=Path)
        parser.add_argument("--"+name+"-sha256")
    args = parser.parse_args(argv)
    try:
        values = []
        for name in ("panel", "profile", "plan", "settings"):
            pin = getattr(args, name+"_sha256")
            values.extend((c.exact_json(c.pinned(getattr(args, name), pin)), pin))
        salt = c.pinned(args.blind_salt_file, args.blind_salt_sha256).decode("ascii")
        built = prepare(*values, args.collection, args.index_sha256, salt)
        artifacts = [(getattr(args, n), getattr(args, n+"_sha256")) for n in ("handoff", "manifest", "scores")]
        if args.operation == "export":
            c.require(all(path is None and pin is None for path, pin in artifacts), "unexpected score artifacts")
            result, code = built[0], 0
        else:
            c.require(all(path is not None and pin is not None for path, pin in artifacts), "all score pins required")
            supplied = [v for path, pin in artifacts for v in (c.pinned(path, pin), pin)]
            result = check(*built, *supplied)
            code = 0 if result["score_coverage"] == "COMPLETE" else 2
        sys.stdout.buffer.write(c.canonical(result))
        return code
    except (ValueError, OSError, TypeError, KeyError, RecursionError, OverflowError):
        print("Invalid or unpinned external evaluation input; qualification HOLD", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
