"""Model-free archive screen for cold-switch-native DEV-RUN data (#137, #50).

Reads the exact receipt and memory bytes once. Never runs a binary/model, rewrites
an archive, upgrades a receipt to acceptance, or treats client overlap as proof of
daemon-side leases. Legacy receipts with missing measurement fields need REVIEW.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

from adaptive_native_report import job, parse, parse_samples, reclamation
from d6_gpu_report import around, vram_rows
from d6_recheck import unload_window
from cold_switch_baseline import evaluate as evaluate_baseline

LIMIT = 4 << 30
TIERS = ("low", "high")


def integer(value):
    return type(value) is int and value > 0


def string(value):
    return isinstance(value, str) and bool(value.strip())


def digest(value):
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def exited(result, success):
    value = result.get("exit")
    return type(value) is int and (value == 0) == success


def attributed(reply, refs, tier, prompt):
    output = refs[tier].get(prompt)
    return (string(output) and output != refs[next(t for t in TIERS if t != tier)].get(prompt)
            and reply.get("ok") is True and reply.get("output") == output)


def unsuccessful(reply):
    # Error strings are observations, not proven refusal causes or typed daemon codes.
    return reply.get("ok") is False and reply.get("output") is None and string(reply.get("error"))


def client_overlap(step):
    flight = step["in_flight"]
    a, b = flight.get("client_started_ns"), step.get("client_started_ns")
    c, d = flight.get("client_finished_ns"), step.get("client_finished_ns")
    return all(map(integer, (a, b, c, d))) and a < b < c and b < d


def completed(step):
    return (integer(step.get("began_ms")) and integer(step.get("completed_ms"))
            and step["began_ms"] <= step["completed_ms"])


def operation(step, exit_code, phase):
    fields = step["fields"]
    return (type(step.get("exit")) is int and step["exit"] == exit_code and fields.get("phase") == phase
            and fields.get("ready") == "false" and digest(fields.get("operation_id")))


def status_reconciled(step):
    status = step.get("status_after")
    if not isinstance(status, dict):
        return False
    fields = step["fields"]
    expected = {k: v for k, v in fields.items() if k != "operation_id"}
    return (status.get("operation_id") == fields.get("operation_id") and type(status.get("exit")) is int
            and status["exit"] == step["exit"] and status.get("fields") == expected)


def drain_timeout_observed(drain):
    detail = drain["fields"].get("detail")
    handle = drain.get("handle_before")
    after = drain.get("handle_after")
    return (string(detail) and detail.startswith("release wait expired with ")
            and "still holding the source" in detail and "target not loaded" in detail
            and integer(handle) and isinstance(after, list) and len(after) == 2 and type(after[0]) is int
            and after[0] == handle)


def readiness_events(data):
    events = data.get("readiness")
    if not isinstance(events, list) or not events or data.get("readiness_poller_finished") is not True:
        return False
    if not all(integer(e.get("t_ms")) and type(e.get("ready")) is bool and isinstance(e.get("models"), list)
               and all(isinstance(m, list) and len(m) == 2 and all(map(string, m)) for m in e["models"])
               and (not e["ready"] or e["models"]) for e in events):
        return False
    return all(a["t_ms"] < b["t_ms"] for a, b in zip(events, events[1:]))


def screen(out):
    receipt = (out / "cold-switch.json").read_bytes()
    memory = (out / "memory-switch.jsonl").read_bytes()
    data = parse(receipt.decode("utf-8-sig"))
    rows = parse_samples(memory)
    steps, refs = data["switches"], data["refs"]
    if not isinstance(steps, list) or set(refs) != set(TIERS):
        raise ValueError("invalid cold switch records")
    drain, failed, empty = data["drain_refusal"], data["failed_target"], data["no_resident"]
    every = steps + [drain, failed]
    marks = [s["began_ms"] for s in every]
    if any(not integer(t) for t in marks):
        raise ValueError("invalid operation time")
    unload = data.get("unload_timing") or {}
    start, end = unload.get("requested_ms"), unload.get("completed_ms")
    ordered = (all(a < b for a, b in zip(marks, marks[1:]))
               and all(completed(s) for s in every) and integer(start) and integer(end)
               and start <= end and all(s["completed_ms"] < t for s, t in zip(every, marks[1:] + [start])))
    order = [(s["from"], s["to"]) for s in steps]
    trips = data.get("round_trips")
    checks = {
        "ten_complete_round_trips": integer(trips) and trips >= 10 and len(order) == 2 * trips
        and order == [TIERS, TIERS[::-1]] * trips,
        "ordered_operation_timing": ordered,
        "prompt_distinct_references": all(string(refs[t].get(p)) for t in TIERS for p in ("short", "long"))
        and all(refs["low"][p] != refs["high"][p] for p in ("short", "long")),
        "ordinary_switches": bool(steps) and all(operation(s, 0, "loaded_unverified") for s in steps),
        "client_overlap_observed": all(client_overlap(s) for s in every),
        "post_probe_status_reconciled": all(status_reconciled(s) for s in every),
        "source_long_attributed": bool(steps) and all(attributed(s["in_flight"], refs, s["from"], "long") for s in steps),
        "target_short_attributed": bool(steps) and all(attributed(s["after"]["to"], refs, s["to"], "short") for s in steps),
        "source_requests_unsuccessful": bool(steps) and all(unsuccessful(s["after"]["from"]) for s in steps),
        "drain_refused_source_observed": operation(drain, 1, "refused") and drain_timeout_observed(drain)
        and attributed(drain["in_flight"], refs, "low", "long") and attributed(drain["low_after"], refs, "low", "short"),
        "rollback_source_observed": (failed["from"], failed["to"]) == TIERS and operation(failed, 5, "rolled_back_unverified")
        and attributed(failed["in_flight"], refs, "low", "long") and attributed(failed["after"]["from"], refs, "low", "short")
        and unsuccessful(failed["after"]["to"]),
        "unloaded_both_requests_unsuccessful": exited(data["unload"], True) and set(empty) == set(TIERS)
        and all(unsuccessful(v) for v in empty.values()),
        "readiness_poll_events_recorded": readiness_events(data),
        "model_digests_unchanged": digest(data.get("exe_sha256")) and set(data["models"]) == set(TIERS)
        and all(digest(v) for v in data["models"].values()) and len(set(data["models"].values())) == 2
        and data["models"] == data["models_after"],
        "graceful_stop": exited(data["stop"], True),
    }
    ids = [s["fields"].get("operation_id") for s in every]
    checks["distinct_operation_ids"] = all(map(digest, ids)) and len(set(ids)) == len(ids)
    summary = job(rows)
    checks["job_limit_and_peak"] = (summary["peak_within_limit"] is True and type(data.get("limit_bytes")) is int
                                    and summary["limit_bytes"] == data["limit_bytes"] == LIMIT)
    checks["job_seen_before_first_switch"] = any(r["t_ms"] <= marks[0] and r.get("job_found") is True for r in rows)
    checks["working_set_samples"] = bool(rows) and all(integer(r.get("working_set_bytes")) for r in rows)
    resident = []
    if ordered and checks["working_set_samples"]:
        rss = [dict(t_ms=r["t_ms"], private_bytes=r["working_set_bytes"]) for r in rows]
        for at, cutoff in zip(marks, marks[1:] + [start]):
            if at == drain["began_ms"]:
                continue  # Drain is a refusal, not a residency transition.
            window = min(30000, cutoff - at - 1)
            resident.append(dict(at_ms=at, private=reclamation(rows, at, window),
                                 working_set=reclamation(rss, at, window)))
    checks["switch_memory_windows_observed"] = bool(resident) and all(
        value.get("settle_ms") is not None for s in resident for value in (s["private"], s["working_set"]))
    post = unload_window(rows, dict(unload=data["unload"], **unload), marks) if ordered else {}
    checks["post_unload_window_observed"] = bool(post)
    status, raw, usable = vram_rows(data.get("vram"))
    layers = data.get("n_gpu_layers")
    gpu = dict(status=status, layers=layers, samples=len(raw), available=len(usable), switches=[])
    if type(layers) is int and layers == 0:
        checks["vram_mode_and_coverage"] = status == "not_sampled" and not raw
    elif integer(layers):
        pid = data.get("daemon_pid")
        coherent = (status == "sampled" and integer(pid) and type(data["vram"].get("pid")) is int
                    and data["vram"]["pid"] == pid and all(integer(r["t_ms"]) for r in raw)
                    and all(a["t_ms"] < b["t_ms"] for a, b in zip(raw, raw[1:])))
        if coherent and ordered:
            for at, cutoff in zip(marks, marks[1:] + [start]):
                if at != drain["began_ms"]:
                    gpu["switches"].append(dict(at_ms=at, **around(usable, at, min(30000, cutoff - at - 1))))
            late = [r for r in usable if end <= r["t_ms"] <= end + 30000]
            gpu["post_unload_mib"] = late[-1]["used_mib"] if late else None
        checks["vram_mode_and_coverage"] = (coherent and bool(gpu["switches"])
                                           and all(s["vram"] == "sampled" for s in gpu["switches"])
                                           and gpu.get("post_unload_mib") is not None)
    else:
        checks["vram_mode_and_coverage"] = False
    measured = evaluate_baseline(data, rows)
    if "empty_baseline" in data:
        checks["same_process_baseline_observed"] = measured["status"] == "OBSERVED"
    return dict(memory_baseline=measured, classification="DEV-RUN", screen="CONSISTENT" if all(checks.values()) else "REVIEW",
                evidence_attested=False, checks=checks, job=summary, transitions=resident, post_unload=post, gpu=gpu,
                receipt_sha256=sha256(receipt).hexdigest(), memory_sha256=sha256(memory).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        result = screen(parser.parse_args().directory)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, ArithmeticError, RecursionError):
        result = dict(classification="DEV-RUN", evidence_attested=False, screen="INVALID")
    print(json.dumps(result, sort_keys=True))
    return int(result["screen"] != "CONSISTENT")


if __name__ == "__main__":
    raise SystemExit(main())
