"""#321 research only: score and compare full versus selected context runs offline.

Reads one JSON object from stdin: {"panel": <panel.py output>, "rows": [...]}.
Each row is one measured request: case_sha256, arm (full/selected), planned cache label
(cold/warm; native state NOT_OBSERVED), rep (int >= 0), prompt_tokens, completion_tokens, ttft_s, total_s,
prefill_ms, peak_working_set_mib, finish_reason, output_text. A failed, refused or cancelled request remains counted. Unmeasured metrics
are null (even for a completed request); no latency is invented for a failure.
TTFT is client first stdout byte, not native TTFT. Pair only successful
stop/stop attempts with the same case, cache and repetition index.

Prints paired statistics only. No pass/fail verdict: a decision needs the
pre-registered thresholds in the #321 design and an owner reading. Exit 0 when
every expected case, arm, planned cache label and repetition is present; 2 otherwise.
"""
import json
import math
import re
import statistics
import sys

ARMS = ("full", "selected")
CACHES = ("cold", "warm")
METRICS = ("prompt_tokens", "completion_tokens", "ttft_s", "total_s", "prefill_ms",
           "peak_working_set_mib")
FIELDS = {"case_sha256", "arm", "cache", "rep", "finish_reason", "output_text", *METRICS}
FINISH = ("stop", "length", "error", "cancelled", "refused", "deadline")
MAX_REPS = 100
MAX_ROWS = 80000


def answer(text):
    """Number-only synthetic oracle, never a substring or ambiguous answer."""
    if type(text) is not str:
        return None
    match = re.fullmatch(r"(?:[0-9]{1,16}|[0-9]{1,3}(?:,[0-9]{3}){1,5})", text.strip())
    return int(match.group().replace(",", "")) if match else None


def two_sided_binomial(k, n):
    """Exact two-sided p for k successes of n at 0.5 (sign and McNemar tests)."""
    if n == 0:
        return None
    tail = sum(math.comb(n, i) for i in range(min(k, n - k) + 1)) / 2 ** n
    return min(1.0, 2 * tail)


def validate(row, reps):
    if type(row) is not dict or set(row) != FIELDS:
        raise ValueError("unexpected row fields")
    if row["arm"] not in ARMS or row["cache"] not in CACHES or row["finish_reason"] not in FINISH:
        raise ValueError("invalid arm, cache or finish reason")
    if type(row["rep"]) is not int or not 0 <= row["rep"] < reps:
        raise ValueError("invalid repetition")
    if row["output_text"] is not None and (type(row["output_text"]) is not str or len(row["output_text"]) > 65536):
        raise ValueError("invalid reply text")
    for key in METRICS:
        value = row[key]
        if value is None:
            continue
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0 or value >= 2**63:
            raise ValueError("invalid measurement")
        if key.endswith("_tokens") and type(value) is not int:
            raise ValueError("token count must be an integer")
    if row["ttft_s"] is not None and row["total_s"] is not None and row["ttft_s"] > row["total_s"]:
        raise ValueError("first output exceeds total")


def index(rows, expected, reps):
    """Map (case, arm, cache) to its repetitions; reject unknown or duplicate rows."""
    table = {}
    for row in rows:
        validate(row, reps)
        if row["case_sha256"] not in expected:
            raise ValueError("unknown case")
        cell = table.setdefault((row["case_sha256"], row["arm"], row["cache"]), {})
        if row["rep"] in cell:
            raise ValueError("duplicate repetition")
        cell[row["rep"]] = row
    return table


def cell_summary(table, expected, arm, cache, reps):
    cells = [table.get((case, arm, cache), {}) for case in expected]
    runs = [run for cell in cells for run in cell.values()]
    good = [run for run in runs if run["finish_reason"] == "stop"]
    out = {"requests": len(runs), "missing": len(expected) * reps - len(runs),
           "errors": sum(run["finish_reason"] not in ("stop", "length") for run in runs),
           "length_limited": sum(run["finish_reason"] == "length" for run in runs),
           "finish_counts": {finish: sum(r["finish_reason"] == finish for r in runs) for finish in FINISH}}
    for key in METRICS:
        values = [r[key] for r in good if r[key] is not None]
        out["median_" + key] = statistics.median(values) if values else None
        out["measured_" + key] = len(values)
    verdicts = [correct(table, case, arm, cache, expected[case], reps) for case in expected]
    out["correct_cases"] = sum(v is True for v in verdicts)
    out["unstable_cases"] = sum(v is None for v in verdicts)
    return out


def correct(table, case, arm, cache, want, reps):
    """True if every repetition is right, False if every one is wrong or absent, None if mixed."""
    cell = table.get((case, arm, cache), {})
    marks = {cell[rep]["finish_reason"] == "stop" and answer(cell[rep]["output_text"]) == want
             if rep in cell else False for rep in range(reps)}
    return marks.pop() if len(marks) == 1 else None


def paired(table, expected, cache, key, reps):
    """Within-rep stop/stop differences, then one median delta per case (sign test)."""
    deltas = []
    matched = 0
    for case in expected:
        full, selected = (table.get((case, arm, cache), {}) for arm in ARMS)
        differences = []
        for rep in range(reps):
            a, b = full.get(rep), selected.get(rep)
            if (a is not None and b is not None and a["finish_reason"] == b["finish_reason"] == "stop"
                    and a[key] is not None and b[key] is not None):
                differences.append(a[key] - b[key])
        matched += len(differences)
        if differences:
            deltas.append(statistics.median(differences))
    nonzero = [d for d in deltas if d != 0]
    return {"pairs": len(deltas), "matched_repetitions": matched,
            "unmatched_repetitions": len(expected) * reps - matched,
            "median_full_minus_selected": statistics.median(deltas) if deltas else None,
            "full_larger": sum(d > 0 for d in deltas), "selected_larger": sum(d < 0 for d in deltas),
            "sign_test_p": two_sided_binomial(sum(d > 0 for d in nonzero), len(nonzero))}

def mcnemar(table, expected, cache, reps):
    complete = [case for case in expected if all(len(table.get((case, arm, cache), {})) == reps for arm in ARMS)]
    marks = [(correct(table, case, "full", cache, expected[case], reps) is True,
              correct(table, case, "selected", cache, expected[case], reps) is True)
             for case in complete]
    only_full = sum(a and not b for a, b in marks)
    only_selected = sum(b and not a for a, b in marks)
    return {"both": sum(a and b for a, b in marks), "only_full": only_full,
            "only_selected": only_selected, "neither": sum(not a and not b for a, b in marks),
            "unmatched_cases": len(expected) - len(complete),
            "exact_p": two_sided_binomial(only_full, only_full + only_selected)}


def report(panel, rows, reps):
    if type(reps) is not int or not 1 <= reps <= MAX_REPS or type(rows) is not list or len(rows) > MAX_ROWS:
        raise ValueError("invalid repetitions or rows")
    try:
        expected = {case["case_sha256"]: case["expected"] for case in panel["cases"]}
    except (TypeError, KeyError):
        raise ValueError("invalid panel") from None
    if not expected or len(expected) != len(panel["cases"]):
        raise ValueError("empty panel or duplicate case")
    table = index(rows, expected, reps)
    cells = {f"{arm}/{cache}": cell_summary(table, expected, arm, cache, reps)
             for arm in ARMS for cache in CACHES}
    compare = {cache: {"accuracy": mcnemar(table, expected, cache, reps),
                       **{key: paired(table, expected, cache, key, reps)
                          for key in METRICS}} for cache in CACHES}
    return {"schema": "gg-core-321-paired-report-v1", "cases": len(expected), "reps": reps,
            "complete": not any(c["missing"] for c in cells.values()),
            "cache_conditions": "PLANNED_LABELS_ONLY_NOT_OBSERVED",
            "cells": cells, "full_vs_selected": compare}


if __name__ == "__main__":
    try:
        data = json.load(sys.stdin)
        result = report(data["panel"], data["rows"], data.get("reps", 1))
    except (ValueError, KeyError, TypeError, RecursionError, OverflowError):
        sys.exit("Invalid input. See the module docstring for the accepted shape.")
    print(json.dumps(result, sort_keys=True, indent=2, allow_nan=False))
    sys.exit(0 if result["complete"] else 2)
