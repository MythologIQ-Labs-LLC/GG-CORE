"""Offline #321 eligibility check. Read only sanitized consumer metadata from stdin.

JSON object with expected_cases (independent list of question SHA-256s) and
rows (array) for one immutable profile. Compare at the eligibility stage only. Each row has case_sha256
(same question in both arms), profile_sha256 (model, tokenizer/template, runtime,
backend, host, sampling and admission settings), arm full/selected, cache cold/warm,
prompt_tokens (exact local count after rendering), output_budget and context.
Missing counts are null. Never substitute provider billing counts. The consumer
must supply both arms in both cache states. No inference or quality verdict.
"""
import json
import re
import sys

FIELDS = {"case_sha256", "profile_sha256", "arm", "cache",
          "prompt_tokens", "output_budget", "context"}
STATES = (("full", "cold"), ("full", "warm"), ("selected", "cold"), ("selected", "warm"))


def validate(row):
    if type(row) is not dict or set(row) != FIELDS:
        raise ValueError("unexpected metadata fields")
    for field in ("case_sha256", "profile_sha256"):
        v = row[field]
        if type(v) is not str or not re.fullmatch("[0-9a-f]{64}", v):
            raise ValueError("invalid identity")
    if (row["arm"], row["cache"]) not in STATES:
        raise ValueError("invalid arm or cache state")
    for field in ("prompt_tokens", "output_budget", "context"):
        v = row[field]
        if field == "prompt_tokens" and v is None:
            continue
        if type(v) is not int or v <= 0:
            raise ValueError("invalid token count")


def check(rows, expected):
    if type(expected) is not list or not expected or not all(
            type(k) is str and re.fullmatch("[0-9a-f]{64}", k) for k in expected):
        raise ValueError("invalid case inventory")
    if len(set(expected)) != len(expected):
        raise ValueError("duplicate expected case")
    if type(rows) is not list or not rows:
        raise ValueError("empty or invalid panel")
    cases = {key: {} for key in expected}
    profiles = set()
    for row in rows:
        validate(row)
        profiles.add((row["profile_sha256"], row["context"], row["output_budget"]))
        if row["case_sha256"] not in cases:
            raise ValueError("unknown case")
        case = cases[row["case_sha256"]]
        key = row["arm"], row["cache"]
        if key in case:
            raise ValueError("duplicate case arm")
        case[key] = row["prompt_tokens"]
    if len(profiles) != 1:
        raise ValueError("mixed profiles or budgets")
    profile, context, budget = profiles.pop()
    reasons = {"missing": 0, "uncounted": 0, "overflow": 0, "cache_mismatch": 0}
    for case in cases.values():
        reasons["missing"] += len(case) != len(STATES)
        reasons["uncounted"] += None in case.values()
        reasons["overflow"] += any(n is not None and n + budget > context for n in case.values())
        reasons["cache_mismatch"] += any(
            (arm, "cold") in case and (arm, "warm") in case
            and case[arm, "cold"] != case[arm, "warm"] for arm in ("full", "selected"))
    return dict(profile_sha256=profile, cases=len(cases), blocked_cases_by_reason=reasons,
                eligible=not any(reasons.values()))


def unique(items):
    if len(dict(items)) != len(items):
        raise ValueError("duplicate field")
    return dict(items)


if __name__ == "__main__":
    try:
        panel = json.load(sys.stdin, object_pairs_hook=unique)
        if type(panel) is not dict or set(panel) != {"expected_cases", "rows"}:
            raise ValueError("invalid panel")
        report = check(panel["rows"], panel["expected_cases"])
    except (ValueError, RecursionError):
        sys.exit("Invalid panel. Supply only paired metadata documented in context_pairs.py.")
    print(json.dumps(report, sort_keys=True))
    sys.exit(0 if report["eligible"] else 2)
