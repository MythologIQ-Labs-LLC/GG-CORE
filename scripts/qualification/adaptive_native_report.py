"""Summaries for the native adaptive DEV-RUN (#50, #137): switches seen by status
polling, Job Object peak against its limit, and per-switch private-memory reclamation
from the sampler's time series. Read-only over files the run already wrote."""
import json
import statistics
from collections import Counter
from pathlib import Path


def samples(out, tag):
    path = Path(out) / f"memory-{tag}.jsonl"
    rows = []
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        if line.strip():
            rows.append(json.loads(line))
    return rows


def switches(events):
    seen, result = set(), []
    for e in events:
        last = (e["status"] or {}).get("last_switch")
        if last and last.get("at_unix_ms") not in seen:
            seen.add(last.get("at_unix_ms"))
            result.append(last)
    return result


def reclamation(rows, at_ms, window_ms=30000):
    before = [r["private_bytes"] for r in rows if at_ms - 3000 <= r["t_ms"] <= at_ms - 300]
    after = [r for r in rows if at_ms <= r["t_ms"] <= at_ms + window_ms]
    if not before or len(after) < 10:
        return {"insufficient_samples": True}
    final = statistics.median(r["private_bytes"] for r in after[-20:])
    settle = next((r["t_ms"] - at_ms for i, r in enumerate(after)
                   if all(abs(x["private_bytes"] - final) <= 0.05 * final for x in after[i:])), None)
    return {"private_before_mib": round(statistics.median(before) / 2**20),
            "private_peak_during_mib": round(max(r["private_bytes"] for r in after) / 2**20),
            "private_settled_mib": round(final / 2**20), "settle_ms": settle,
            "series_mib": [[r["t_ms"] - at_ms, round(r["private_bytes"] / 2**20)] for r in after[::4]]}


def job(rows):
    peaks = [int(r["job_peak_bytes"]) for r in rows if r.get("job_peak_bytes")]
    limits = {r["job_limit_bytes"] for r in rows if r.get("job_limit_bytes")}
    peak = max(peaks) if peaks else None
    limit = int(next(iter(limits))) if len(limits) == 1 else None
    return {"job_found": any(r.get("job_found") for r in rows), "limit_bytes": limit, "peak_bytes": peak,
            "peak_within_limit": None if peak is None or limit is None else peak <= limit}


def requests(log):
    errors = Counter((r["error"] or "")[:80] for r in log if not r["ok"])
    return {"total": len(log), "ok": sum(r["ok"] for r in log),
            "served_by_requested_tier": sum(r["served_by_requested"] for r in log),
            "ok_but_unattributed": sum(r["ok"] and not r["served_by_requested"] for r in log),
            "by_tier": dict(Counter(r["tier"] for r in log)), "errors": dict(errors)}


def summarise_run(out, result):
    run = result["run"]
    rows = samples(out, "adaptive")
    seen = switches(run["status_events"])
    tamper, empty = run["tamper"], run["no_resident"]
    checks = {
        "upshift_low_to_high": bool(run["upshift"]),
        # A downshift only counts after an observed upshift; "low" from the start is no evidence.
        "downshift_high_to_low": bool(run["upshift"]) and bool(run["downshift"])
        and any(x.get("to_tier") == "low" for x in seen),
        "tampered_target_not_adopted": bool(tamper["status"]) and tamper["status"].get("current_tier") == "low",
        "low_serves_after_tamper": tamper["low_answers_after"]["ok"],
        "tamper_file_restored": tamper["restored_sha_ok"],
        "no_resident_refuses": not empty["infer_low"]["ok"] and not empty["infer_high"]["ok"],
        "job_peak_within_limit": job(rows)["peak_within_limit"],
        "graceful_stop": run["stop"]["exit"] == 0,
    }
    if not run["upshift"]:
        checks["held_reason"] = (run.get("held") or {}).get("last_decision")
    return {"checks": checks, "switches": seen, "job": job(rows),
            "reclamation": [dict(s, **reclamation(rows, s["at_unix_ms"])) for s in seen if s.get("at_unix_ms")],
            "requests": requests(run["requests"]),
            "tiers": {k: {x: v.get(x) for x in ("quality_bps", "p95_inference_ms", "cold_load_ms", "runtime_sha256",
                                                 "environment_sha256", "fingerprint_stable", "repeat_identical")}
                      for k, v in result["measurements"].items()}}
