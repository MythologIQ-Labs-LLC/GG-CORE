"""Summaries for the native adaptive DEV-RUN (#50, #137): switches seen by status
polling, Job Object peak against its limit, and per-switch private-memory reclamation
from the sampler's time series. Read-only over files the run already wrote."""
import json
import statistics
from collections import Counter
from pathlib import Path

from d6_gpu_report import gpu_section


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate field")
    return obj


def invalid_number(_):
    raise ValueError("invalid number")


def parse(raw):
    return json.loads(raw, object_pairs_hook=unique, parse_constant=invalid_number)


def samples(out, tag):
    path = Path(out) / f"memory-{tag}.jsonl"
    return parse_samples(path.read_bytes())


def parse_samples(raw):
    rows = []
    for line in raw.decode("utf-8-sig").splitlines():
        if line.strip():
            r = parse(line)
            if (type(r["t_ms"]) is not int or type(r["private_bytes"]) is not int
                    or r["private_bytes"] <= 0 or (rows and r["t_ms"] <= rows[-1]["t_ms"])):
                raise ValueError("invalid memory series")
            rows.append(r)
    return rows


def last_switch(event):
    """(wellformed, switch). A poll gap (status None) or a status without a switch is
    well formed; any other shape is malformed and is reported, never silently dropped."""
    if not isinstance(event, dict) or not isinstance(event.get("status"), (dict, type(None))):
        return False, None
    last = (event["status"] or {}).get("last_switch")
    if last is None:
        return True, None
    ok = isinstance(last, dict) and type(last.get("at_unix_ms")) is int
    return ok, last if ok else None


def switches(events):
    seen, result = set(), []
    for _, last in map(last_switch, events):
        if last and last["at_unix_ms"] not in seen:
            seen.add(last["at_unix_ms"])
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


def positive_bytes(value):
    if isinstance(value, str) and value.isascii() and value.isdecimal():
        value = int(value)
    return value if type(value) is int and value > 0 else None


def job(rows):
    peaks, limits = [], set()
    found = invalid = over = False
    for r in rows:
        if r.get("job_found") is not True:
            # The daemon creates its Job after preload. A later gap is material.
            invalid |= found or bool(r.get("job_peak_bytes") or r.get("job_limit_bytes"))
            continue
        found = True
        peak = positive_bytes(r.get("job_peak_bytes"))
        limit = positive_bytes(r.get("job_limit_bytes"))
        if peak is None or limit is None:
            invalid = True
            continue
        over |= peak > limit
        invalid |= bool(peaks and peak < peaks[-1])
        peaks.append(peak)
        limits.add(limit)
    limit = next(iter(limits)) if len(limits) == 1 else None
    complete = bool(peaks) and not invalid and limit is not None
    return {"job_found": found, "limit_bytes": limit, "peak_bytes": max(peaks, default=None),
            "peak_within_limit": False if over else (True if complete else None)}


def attributed(answer, tier, measurements):
    low, high = (measurements[t] for t in ("low", "high"))
    for model in (low, high):
        value = model.get("fingerprint")
        if model.get("fingerprint_stable") is not True or not isinstance(value, str) or not value.strip():
            return False
    return (low["fingerprint"] != high["fingerprint"] and answer.get("ok") is True
            and answer.get("output") == measurements[tier]["fingerprint"])


def observed(snapshot, seen, current, target, outcome, after):
    if not snapshot or snapshot.get("enabled") is not True or snapshot.get("current_tier") != current:
        return None
    last = snapshot.get("last_switch") or {}
    at = last.get("at_unix_ms")
    if (type(at) is int and after is not None and at > after and last in seen
            and last.get("to_tier") == target and last.get("outcome") == outcome):
        return at
    return None


def transition_checks(run, seen, measurements):
    tamper = run["tamper"]
    up = observed(run["upshift"], seen, "high", "high", "loaded_unverified", 0)
    down = observed(run["downshift"], seen, "low", "low", "loaded_unverified", up)
    rollback = observed(tamper["status"], seen, "low", "high", "rolled_back_unverified", down)
    # A reported tier alone does not establish that the intended model served a request.
    high_ok = bool(up) and attributed(run["high_answers"], "high", measurements)
    low_ok = high_ok and bool(down) and attributed(run["low_answers"], "low", measurements)
    return {"upshift_low_to_high": high_ok, "downshift_high_to_low": low_ok,
            "tampered_target_not_adopted": low_ok and bool(rollback),
            "low_serves_after_tamper": low_ok and bool(rollback)
            and attributed(tamper["low_answers_after"], "low", measurements)}


def series(rows, seen, cutoff=None):
    if cutoff is not None:
        rows = [r for r in rows if r["t_ms"] < cutoff]
    results = []
    for i, switch in enumerate(seen):
        start = switch["at_unix_ms"]
        window = 30000
        if i + 1 < len(seen):
            window = min(window, seen[i+1]["at_unix_ms"] - start - 1)
        results.append(dict(switch, **reclamation(rows, start, window)))
    return results


def requests(log):
    errors = Counter((r["error"] or "")[:80] for r in log if not r["ok"])
    return {"total": len(log), "ok": sum(r["ok"] for r in log),
            "served_by_requested_tier": sum(r["served_by_requested"] for r in log),
            "ok_but_unattributed": sum(r["ok"] and not r["served_by_requested"] for r in log),
            "by_tier": dict(Counter(r["tier"] for r in log)), "errors": dict(errors)}


def attribution(tamper, accepted=False, events=()):
    """Rollback cause from the daemon's code on the accepted rollback, reported apart from
    the memory and transition checks. Absent or unrecognised codes stay unknown."""
    snapshot = tamper.get("status")
    snapshot = snapshot if isinstance(snapshot, dict) else {}
    last = snapshot.get("last_switch")
    at = last.get("at_unix_ms") if isinstance(last, dict) else None
    code = snapshot.get("last_switch_cause")
    start, end = tamper.get("target_ready_ms"), tamper.get("observation_end_ms")
    if not (accepted and code == tamper.get("cause_code")
            and all(type(t) is int for t in (start, end, at)) and start < at <= end
            and any(isinstance(e, dict) and e.get("status") == snapshot
                    and type(e.get("t_ms")) is int and at <= e["t_ms"] <= end for e in events)):
        code = None
    known = code if code in ("target_hash_mismatch", "unknown") else None
    return {"cause_code": known or "unknown", "daemon_reported": known is not None,
            "target_hash_mismatch": known == "target_hash_mismatch"}


def summarise_run(out, result, rows=None):
    run = result["run"]
    if rows is None:
        rows = samples(out, "adaptive")
    seen = switches(run["status_events"])
    tamper, empty = run["tamper"], run["no_resident"]
    checks = {
        **transition_checks(run, seen, result["measurements"]),
        "tamper_file_restored": tamper["restored_sha_ok"],
        "no_resident_refuses": empty["infer_low"]["ok"] is False and empty["infer_high"]["ok"] is False,
        "job_peak_within_limit": job(rows)["peak_within_limit"],
        "graceful_stop": run["stop"]["exit"] == 0,
        "status_events_wellformed": all(ok for ok, _ in map(last_switch, run["status_events"])),
    }
    if not run["upshift"]:
        checks["held_reason"] = (run.get("held") or {}).get("last_decision")
    cause = attribution(tamper, checks["tampered_target_not_adopted"], run["status_events"])
    return {"checks": checks, "attribution": cause, "gpu": gpu_section(result, seen), "switches": seen, "job": job(rows),
            "reclamation": series(rows, seen, empty.get("requested_ms")),
            "requests": requests(run["requests"]),
            "tiers": {k: {x: v.get(x) for x in ("quality_bps", "p95_inference_ms", "cold_load_ms", "runtime_sha256",
                                                 "environment_sha256", "fingerprint_stable", "repeat_identical")}
                      for k, v in result["measurements"].items()}}
