"""Recompute D6 diagnostic checks from an archived adaptive run. No model or daemon required.

Run python -B scripts/qualification/d6_recheck.py DIRECTORY and compare both digests
with the archived manifest. Refusal causes, custody and acceptance require separate review.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

from adaptive_native_report import parse, parse_samples, summarise_run


def screen(out):
    receipt = (out / "adaptive-native.json").read_bytes()
    memory = (out / "memory-adaptive.jsonl").read_bytes()
    data = parse(receipt.decode("utf-8-sig"))
    rows = parse_samples(memory)
    report = summarise_run(out, data, rows)
    checks = {k: v is True for k, v in report["checks"].items() if k != "held_reason"}
    checks["both_requests_unsuccessful"] = checks.pop("no_resident_refuses")
    run = data["run"]
    checks["unload_completed"] = run["no_resident"]["unload"]["exit"] == 0
    checks["job_limit_4_gib"] = report["job"]["limit_bytes"] == 4 << 30
    checks["flood_attributed"] = bool(run["requests"]) and all(
        r["ok"] is True and r["served_by_requested"] is True and r["tier"] in ("low", "high")
        for r in run["requests"])
    times = [s["at_unix_ms"] for s in report["switches"]]
    checks["ordered_job_coverage"] = (len(times) >= 3 and all(a < b for a, b in zip(times, times[1:]))
                                      and any(r["job_found"] is True and r["t_ms"] <= times[0] for r in rows))
    settle = [s.get("settle_ms") for s in report["reclamation"]]
    checks["settle_observed"] = bool(settle) and None not in settle
    return dict(classification="DEV-RUN", screen="CONSISTENT" if all(checks.values()) else "REVIEW",
                checks=checks, job=report["job"], settle_ms=settle, requests=len(run["requests"]),
                receipt_sha256=sha256(receipt).hexdigest(), memory_sha256=sha256(memory).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        result = screen(parser.parse_args().directory)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, ArithmeticError, RecursionError):
        result = dict(classification="DEV-RUN", screen="INVALID")
    print(json.dumps(result, sort_keys=True))
    return int(result["screen"] != "CONSISTENT")


if __name__ == "__main__":
    raise SystemExit(main())
