"""Recompute D6 diagnostic checks from an archived adaptive run. No model or daemon required.

Run python -B scripts/qualification/d6_recheck.py DIRECTORY (adaptive-26e9f90a/out1 for the original run) and compare both digests
with the archived manifest. Refusal causes, custody and acceptance require separate review.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

from adaptive_native_report import parse, parse_samples, reclamation, summarise_run
from d6_gpu_report import vram_observed


def working_set(rows, times):
    if not times or any(type(r.get("working_set_bytes")) is not int or r["working_set_bytes"] <= 0
                        for r in rows):
        return []
    rss = [dict(t_ms=r["t_ms"], private_bytes=r["working_set_bytes"]) for r in rows]
    result = []
    for start, end in zip(times, times[1:] + [times[-1] + 30001]):
        window = min(30000, end - start - 1)
        values = reclamation(rss, start, window)
        result.append({k.removeprefix("private_"): v for k, v in values.items()})
    return result


def unload_window(rows, empty, times):
    start, end = empty.get("requested_ms"), empty.get("completed_ms")
    if (not times or type(start) is not int or type(end) is not int
            or not times[-1] < start <= end or empty["unload"]["exit"] != 0):
        return {}
    after = [r for r in rows if end <= r["t_ms"] <= end + 30000]
    stamps = [end] + [r["t_ms"] for r in after] + [end + 30000]
    if max(b - a for a, b in zip(stamps, stamps[1:])) > 1000:
        return {}
    if any(type(r.get("working_set_bytes")) is not int or r["working_set_bytes"] <= 0 for r in after):
        return {}
    return {"samples": len(after), "span_ms": stamps[-2] - stamps[1],
            "final_commit_bytes": after[-1]["private_bytes"],
            "last_working_set_bytes": after[-1]["working_set_bytes"]}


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
    empty = run["no_resident"]
    window = unload_window(rows, empty, times)
    checks["unload_coverage"] = bool(window)
    cutoff = empty.get("requested_ms")
    resident = working_set([r for r in rows if cutoff is None or r["t_ms"] < cutoff], times)
    checks["working_set_observed"] = bool(resident) and all(r.get("settle_ms") is not None for r in resident)
    if report["gpu"]["n_gpu_layers"] not in (0, "not_recorded"):
        # A GPU run without a per-process VRAM series is never CONSISTENT.
        checks["vram_observed"] = vram_observed(report["gpu"])
    return dict(attribution=report["attribution"], gpu=report["gpu"], post_unload=window, working_set_mib=resident, classification="DEV-RUN", screen="CONSISTENT" if all(checks.values()) else "REVIEW",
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
