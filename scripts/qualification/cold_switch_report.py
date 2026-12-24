"""Summary for cold_switch_native.py (#137): Job Object peak against its limit,
per-switch private-memory reclamation, resident-memory drift across round trips,
attribution of every answer by greedy output, and readiness during switches.
Read-only over the run's own files."""
import statistics

from adaptive_native_report import job, reclamation, samples


def served_by(output, refs):
    if not isinstance(output, str) or not output.strip():
        return None
    hits = [t for t, r in refs.items() if output is not None and output in (r["short"], r["long"])]
    return hits[0] if len(hits) == 1 else None


def per_switch(s, refs, rows, next_ms=None):
    flight, after = s["in_flight"], s["after"]
    # Success is loaded_unverified (exit 0): the target is loaded, but the daemon makes no
    # readiness claim until a real inference proves it. This run's "after" inference is that proof.
    ok = s["exit"] == 0 and s["fields"].get("phase") == "loaded_unverified"
    return {"from": s["from"], "to": s["to"], "ok": ok, "client_ms": s["ms"], "phase": s["fields"].get("phase"),
            "in_flight_ok": flight.get("ok"), "in_flight_served_by": served_by(flight.get("output"), refs) if flight.get("ok") is True else None,
            "target_answers_as": served_by(after["to"]["output"], refs) if after["to"]["ok"] is True else None,
            "source_refused": not after["from"]["ok"], "source_error": after["from"]["error"],
            # The window ends before the next switch so its load is never counted as this one's residue.
            **reclamation(rows, s["began_ms"], min(45000, (next_ms or 1 << 62) - s["began_ms"] - 500))}


def resident_drift(rows, switches):
    """Median private MiB of each settled residency, in order; growth shows up as a trend."""
    marks = [s["began_ms"] for s in switches]
    spans = list(zip([rows[0]["t_ms"]] + marks, marks))
    out = []
    for (start, end), tier in zip(spans, [s["from"] for s in switches]):
        window = [r["private_bytes"] for r in rows if end - 8000 <= r["t_ms"] <= end - 1000 and r["t_ms"] > start]
        if window:
            out.append({"tier": tier, "private_mib": round(statistics.median(window) / 2**20)})
    return out


def readiness_gaps(events, switches):
    gaps = []
    for s in switches:
        during = [e for e in events if s["began_ms"] <= e["t_ms"] <= s["began_ms"] + s["ms"] + 1000]
        gaps.append({"from": s["from"], "to": s["to"], "states": [(e["ready"], e["models"]) for e in during]})
    return gaps


def summarise(out, result):
    steps = result["switches"]
    order = [("low", "high"), ("high", "low")]
    if (not steps or len(steps) % 2 or
            any((s["from"], s["to"]) != order[i % 2] for i, s in enumerate(steps))):
        raise ValueError("expected complete low-high-low round trips")
    rows = samples(out, "switch")
    refs, switches = result["refs"], result["switches"]
    starts = [s["began_ms"] for s in switches] + [result["drain_refusal"].get("began_ms")]
    reports = [per_switch(s, refs, rows, nxt) for s, nxt in zip(switches, starts[1:])]
    drain, failed, empty = result["drain_refusal"], result["failed_target"], result["no_resident"]
    checks = {
        "all_switches_completed": all(r["ok"] for r in reports),
        "in_flight_served_by_source": all(r["in_flight_served_by"] == r["from"] for r in reports),
        "target_serves_after_switch": all(r["target_answers_as"] == r["to"] for r in reports),
        "source_refused_after_switch": all(r["source_refused"] for r in reports),
        "drain_timeout_refused_and_source_kept": drain["fields"].get("phase") == "refused"
        and "operation_id" in drain["fields"] and served_by(drain["low_after"]["output"], refs) == "low"
        and served_by(drain["in_flight"].get("output"), refs) == "low",
        "failed_target_restores_source": failed["fields"].get("phase") == "rolled_back_unverified"
        and served_by(failed["after"]["from"]["output"], refs) == "low" and not failed["after"]["to"]["ok"],
        "no_resident_refuses": set(empty) == {"low", "high"} and all(v["ok"] is False for v in empty.values()),
        "job_peak_within_limit": job(rows)["peak_within_limit"],
        "models_unchanged": result["models"] == result["models_after"],
        "graceful_stop": result["stop"]["exit"] == 0,
    }
    return {"checks": checks, "job": job(rows), "switches": reports,
            "resident_drift": resident_drift(rows, switches + [failed]),
            "readiness": readiness_gaps(result["readiness"], switches)}
