"""#321 research only: score and compare full versus selected context runs offline.

Reads one JSON object from stdin: {"panel": <panel.py output>, "rows": [...]}.
Each row is one measured request: case_sha256, arm (full/selected), cache
(cold/warm), rep (int >= 0), prompt_tokens, completion_tokens, ttft_s, total_s,
prefill_ms, peak_working_set_mib, finish_reason, output_text. A request that
failed or was refused carries finish_reason "error" and null measurements; it is
kept and counted, never dropped.

Prints paired statistics only. No pass/fail verdict: a decision needs the
pre-registered thresholds in the #321 design and an owner reading. Exit 0 when
every expected case, arm, cache state and repetition is present; 2 otherwise.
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
FINISH = ("stop", "length", "error")


def answer(text):
    """First integer in the reply, or None. Digit-group commas are removed."""
    if type(text) is not str:
        return None
    match = re.search(r"\d+", re.sub(r"(?<=\d),(?=\d{3})", "", text))
    return int(match.group()) if match else None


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
    for key in METRICS:
        value = row[key]
        if value is None and row["finish_reason"] == "error":
            continue
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise ValueError("invalid measurement")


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
    good = [run for run in runs if run["finish_reason"] != "error"]
    out = {"requests": len(runs), "missing": len(expected) * reps - len(runs),
           "errors": len(runs) - len(good),
           "length_limited": sum(run["finish_reason"] == "length" for run in good)}
    for key in METRICS:
        out["median_" + key] = statistics.median(r[key] for r in good) if good else None
    verdicts = [correct(table, case, arm, cache, expected[case], reps) for case in expected]
    out["correct_cases"] = sum(v is True for v in verdicts)
    out["unstable_cases"] = sum(v is None for v in verdicts)
    return out


def correct(table, case, arm, cache, want, reps):
    """True if every repetition is right, False if every one is wrong or absent, None if mixed."""
    cell = table.get((case, arm, cache), {})
    marks = {answer(cell[rep]["output_text"]) == want if rep in cell else False
             for rep in range(reps)}
    return marks.pop() if len(marks) == 1 else None


def case_median(table, case, arm, cache, key):
    values = [run[key] for run in table.get((case, arm, cache), {}).values()
              if run["finish_reason"] != "error"]
    return statistics.median(values) if values else None


def paired(table, expected, cache, key):
    """Per-case full minus selected, with an exact sign test."""
    deltas = []
    for case in expected:
        full, selected = (case_median(table, case, arm, cache, key) for arm in ARMS)
        if full is not None and selected is not None:
            deltas.append(full - selected)
    nonzero = [d for d in deltas if d != 0]
    return {"pairs": len(deltas), "median_full_minus_selected": statistics.median(deltas) if deltas else None,
            "full_larger": sum(d > 0 for d in deltas), "selected_larger": sum(d < 0 for d in deltas),
            "sign_test_p": two_sided_binomial(sum(d > 0 for d in nonzero), len(nonzero))}


def mcnemar(table, expected, cache, reps):
    marks = [(correct(table, case, "full", cache, want, reps) is True,
              correct(table, case, "selected", cache, want, reps) is True)
             for case, want in expected.items()]
    only_full = sum(a and not b for a, b in marks)
    only_selected = sum(b and not a for a, b in marks)
    return {"both": sum(a and b for a, b in marks), "only_full": only_full,
            "only_selected": only_selected, "neither": sum(not a and not b for a, b in marks),
            "exact_p": two_sided_binomial(only_full, only_full + only_selected)}


def report(panel, rows, reps):
    if type(reps) is not int or reps < 1 or type(rows) is not list:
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
                       **{key: paired(table, expected, cache, key)
                          for key in ("prompt_tokens", "ttft_s", "total_s", "prefill_ms",
                                      "peak_working_set_mib")}} for cache in CACHES}
    return {"schema": "gg-core-321-paired-report-v1", "cases": len(expected), "reps": reps,
            "complete": not any(c["missing"] for c in cells.values()),
            "cells": cells, "full_vs_selected": compare}


if __name__ == "__main__":
    try:
        data = json.load(sys.stdin)
        result = report(data["panel"], data["rows"], data.get("reps", 1))
    except (ValueError, KeyError, TypeError, RecursionError):
        sys.exit("Invalid input. See the module docstring for the accepted shape.")
    print(json.dumps(result, sort_keys=True, indent=2, allow_nan=False))
    sys.exit(0 if result["complete"] else 2)
