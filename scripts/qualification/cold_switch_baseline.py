"""Opt-in, same-daemon empty/loaded/empty measurement controls (#137).

No threshold for acceptable memory growth is authorized by this helper.
The Windows collector measures process commit, working set, total handle count
and (when available) dedicated per-process GPU memory, not model mappings.
"""
import time
from statistics import median

from adaptive_native_report import parse
from d6_gpu_report import vram_rows

WINDOW_MS = 30000
CPU_GAP_MS = 1000
GPU_GAP_MS = 2500
TIER_WINDOW_MS = 6000
METRICS = ("private_bytes", "working_set_bytes", "handle_count")
BASELINES = ("cold_empty", "warm_empty", "final_empty")


def now_ms():
    return time.time_ns() // 1_000_000


def integer(value, minimum=1):
    return type(value) is int and value >= minimum


def code(value, expected):
    return type(value) is int and value == expected


def snapshot(d, clock=now_ms):
    """Closed model roster, live/ready distinction, no raw CLI output in record."""
    listed = d.cli("models", "list", "--json", timeout=30)
    if not code(listed.get("exit"), 0):
        raise ValueError("baseline-registry-unavailable")
    doc = parse(listed["out"])
    if not isinstance(doc, dict) or not isinstance(doc.get("models"), list):
        raise ValueError("baseline-registry-shape")
    rows, ids, handles = [], set(), set()
    for row in doc["models"]:
        if not isinstance(row, dict):
            raise ValueError("baseline-registry-shape")
        model, handle, state = row.get("model_id"), row.get("handle_id"), row.get("state")
        if (not isinstance(model, str) or not model or model in ids or not integer(handle)
                or handle in handles or state not in ("loading", "ready", "unloading")):
            raise ValueError("baseline-registry-identity")
        ids.add(model)
        handles.add(handle)
        rows.append({"model_id": model, "handle_id": handle, "state": state})
    return {"pid": d.proc.pid, "models": rows,
            "live_exit": d.cli("live", timeout=30)["exit"],
            "ready_exit": d.cli("ready", timeout=30)["exit"], "at_ms": clock()}


def empty_snapshot(value, pid):
    return (isinstance(value, dict) and integer(value.get("pid")) and value["pid"] == pid
            and integer(value.get("at_ms")) and value.get("models") == []
            and code(value.get("live_exit"), 0) and code(value.get("ready_exit"), 1))


def loaded_snapshot(value, pid):
    if not isinstance(value, dict):
        return False
    rows = value.get("models")
    return (integer(value.get("pid")) and value["pid"] == pid and integer(value.get("at_ms"))
            and code(value.get("live_exit"), 0) and code(value.get("ready_exit"), 0)
            and isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict)
            and rows[0].get("model_id") == "low" and rows[0].get("state") == "ready"
            and integer(rows[0].get("handle_id")))


def wait_state(d, predicate, timeout=300, sleep=time.sleep, monotonic=time.monotonic):
    end = monotonic() + timeout
    while monotonic() < end:
        if d.proc.poll() is not None:
            raise ValueError("baseline-daemon-exited")
        try:
            state = snapshot(d)
        except (ValueError, OSError):
            state = None
        if predicate(state, d.proc.pid):
            return state
        sleep(0.25)
    raise ValueError("baseline-state-timeout")


def empty_window(d, *, sleep=time.sleep, clock=now_ms):
    before = snapshot(d, clock)
    if not empty_snapshot(before, d.proc.pid):
        raise ValueError("baseline-not-empty-before")
    start = clock()
    # Extra cadence margin makes the requested 30s measurement window complete
    # before the next CLI probe. No workload or model operation in this interval.
    sleep((WINDOW_MS + 1000) / 1000)
    end = start + WINDOW_MS
    after = snapshot(d, clock)
    if not empty_snapshot(after, d.proc.pid) or after["at_ms"] < end:
        raise ValueError("baseline-not-empty-after")
    return {"start_ms": start, "end_ms": end, "before": before, "after": after}


def load_low(d, model):
    before = now_ms()
    result = d.cli("models", "load", model, "--id", "low", timeout=300)
    if not code(result.get("exit"), 0):
        raise ValueError("baseline-load-refused")
    state = wait_state(d, loaded_snapshot)
    return {"exit": 0, "started_ms": before, "state": state}


def unload_low(d):
    before = now_ms()
    result = d.cli("models", "unload", "low", "--wait-ms", "30000", timeout=120)
    if not code(result.get("exit"), 0):
        raise ValueError("baseline-unload-refused")
    state = wait_state(d, empty_snapshot)
    return {"exit": 0, "started_ms": before, "state": state}


def prepare(d, path, prove, record):
    """Warm the low model once, release it, then establish warmed-empty baseline."""
    wait_state(d, empty_snapshot)
    record["cold_empty"] = empty_window(d)
    record["warm_load"] = load_low(d, path)
    answer = prove()
    # Only the boolean is retained. A failed/empty reference cannot prove use.
    record["warm_served"] = (isinstance(answer, dict) and all(
        isinstance(answer.get(k), str) and bool(answer[k].strip()) for k in ("short", "long")))
    if not record["warm_served"]:
        raise ValueError("baseline-warm-inference-refused")
    record["warm_unload"] = unload_low(d)
    record["warm_empty"] = empty_window(d)
    record["journey_load"] = load_low(d, path)


def wellformed_window(win, pid):
    if not isinstance(win, dict):
        return False
    start, end = win.get("start_ms"), win.get("end_ms")
    return (integer(start) and integer(end) and end - start == WINDOW_MS
            and empty_snapshot(win.get("before"), pid) and empty_snapshot(win.get("after"), pid)
            and win["before"]["at_ms"] <= start < end <= win["after"]["at_ms"])


def valid_operation(op, pid, predicate, lower, upper):
    return (isinstance(op, dict) and code(op.get("exit"), 0) and integer(op.get("started_ms"))
            and predicate(op.get("state"), pid)
            and lower <= op["started_ms"] <= op["state"]["at_ms"] <= upper)


def series(rows, start, end, gap, metric, *, available=lambda row: True):
    """Use only a bounded, covered time window; never fill gaps with zeros."""
    inside = [r for r in rows if start <= r["t_ms"] <= end and available(r)]
    if not inside:
        return None
    ts = [start] + [r["t_ms"] for r in inside] + [end]
    values = [r.get(metric) for r in inside]
    if (max(b-a for a,b in zip(ts,ts[1:])) > gap
            or not all(integer(v, 0 if metric in ("handle_count", "used_mib") else 1) for v in values)):
        return None
    return {"samples": len(values), "min": min(values), "median": median(values),
            "max": max(values), "last": values[-1]}


def difference(final, base):
    return None if final is None or base is None else final["median"] - base["median"]


def evaluate(data, rows):
    """Read-only diagnostic, not an acceptance or leak-free verdict."""
    record = data.get("empty_baseline")
    if record is None:
        return {"status": "NOT_RECORDED", "reclamation_proven": False}
    pid = data.get("daemon_pid")
    if not isinstance(record, dict) or not integer(pid):
        raise ValueError("invalid empty baseline record")
    report = {"status": "INCOMPLETE", "reclamation_proven": False, "windows": {}, "deltas": {},
              "tiers": {}, "checks": {}}
    checks = report["checks"]
    marks = [record.get(name) for name in BASELINES]
    checks["empty_windows"] = all(wellformed_window(win, pid) for win in marks)
    checks["same_process_samples"] = bool(rows) and all(
        integer(r.get("pid")) and r["pid"] == pid and integer(r.get("process_started_ms"))
        and integer(r.get("handle_count"), 0) and r["process_started_ms"] <= r["t_ms"] for r in rows
    ) and len({r["process_started_ms"] for r in rows}) == 1
    checks["same_process_samples"] &= all(a["t_ms"] < b["t_ms"] for a,b in zip(rows,rows[1:]))
    checks["binary_unchanged"] = (isinstance(data.get("exe_sha256"), str)
                                   and len(data["exe_sha256"]) == 64
                                   and all(c in "0123456789abcdef" for c in data["exe_sha256"])
                                   and data.get("exe_sha256_after") == data["exe_sha256"])
    checks["warm_inference"] = record.get("warm_served") is True
    checks["collector_complete"] = (data.get("collector_status") == "COMPLETE"
                                    and isinstance(data.get("stop"), dict)
                                    and code(data["stop"].get("exit"), 0)
                                    and code(data["stop"].get("sampler_exit"), 0))
    if not checks["empty_windows"] or not checks["same_process_samples"]:
        return report
    cold, warm, final = marks
    steps = data.get("switches")
    if (not isinstance(steps, list) or not integer(data.get("round_trips"), 10)
            or len(steps) != 2 * data["round_trips"]
            or any((s.get("from"), s.get("to")) != (("low","high") if i % 2 == 0 else ("high","low"))
                   for i,s in enumerate(steps))):
        return report
    first = steps[0].get("began_ms")
    unloaded = data.get("unload_timing")
    finished = unloaded.get("completed_ms") if isinstance(unloaded, dict) else None
    load, unload, reload = (record.get(k) for k in ("warm_load", "warm_unload", "journey_load"))
    checks["ordered_lifecycle"] = (integer(first) and integer(finished)
        and valid_operation(load, pid, loaded_snapshot, cold["after"]["at_ms"], warm["before"]["at_ms"])
        and valid_operation(unload, pid, empty_snapshot, load["state"]["at_ms"], warm["before"]["at_ms"])
        and valid_operation(reload, pid, loaded_snapshot, warm["after"]["at_ms"], first)
        and load["state"]["models"][0]["handle_id"] != reload["state"]["models"][0]["handle_id"]
        and first < finished <= final["before"]["at_ms"]
        and rows[0]["process_started_ms"] <= cold["before"]["at_ms"]
        and cold["end_ms"] < warm["start_ms"] < final["start_ms"])
    if not checks["ordered_lifecycle"]:
        return report
    gpu_status, raw, usable = vram_rows(data.get("vram"))
    layers = data.get("n_gpu_layers")
    gpu = integer(layers)
    if gpu:
        checks["gpu_sample_identity"] = (gpu_status == "sampled"
            and integer(data["vram"].get("pid")) and data["vram"]["pid"] == pid
            and all(integer(r["t_ms"]) for r in raw)
            and all(a["t_ms"] < b["t_ms"] for a,b in zip(raw,raw[1:])))
        if not checks["gpu_sample_identity"]:
            usable = []
    else:
        checks["gpu_sample_identity"] = code(layers, 0) and gpu_status == "not_sampled" and not raw
    def metrics(start, end):
        values = {k: series(rows, start, end, CPU_GAP_MS, k) for k in METRICS}
        if gpu:
            values["vram_mib"] = series(usable, start, end, GPU_GAP_MS, "used_mib")
        return values
    for name, window in zip(BASELINES, marks):
        report["windows"][name] = metrics(window["start_ms"], window["end_ms"])
    checks["cpu_baseline_coverage"] = all(v[k] is not None for v in report["windows"].values() for k in METRICS)
    # CUDA may not have initialized before first load; cold GPU usage can be
    # genuinely unreported, never substitute zero. Warm and final must cover.
    checks["warm_gpu_baseline_coverage"] = not gpu or all(
        report["windows"][k]["vram_mib"] is not None for k in ("warm_empty", "final_empty"))
    for k in report["windows"]["warm_empty"]:
        report["deltas"][k] = {name: difference(report["windows"]["final_empty"][k], report["windows"][base][k])
                               for name,base in (("final_minus_cold", "cold_empty"), ("final_minus_warm", "warm_empty"))}
    # Fixed six-second windows before the next switch, ending one second
    # before its invocation (the next request begins ~400ms before it).
    # Require actual completion of the prior probes before the window.
    drain = data.get("drain_refusal")
    bounds = steps[1:] + [drain]
    tiers = {"low": [], "high": []}
    for step, next_step in zip(steps,bounds):
        if not isinstance(next_step, dict) or step.get("to") not in tiers:
            return report
        after = step.get("probes_completed_ms")
        at = next_step.get("began_ms")
        if not integer(after) or not integer(at):
            return report
        end = at - 1000
        start = end - TIER_WINDOW_MS
        if not integer(step.get("completed_ms")) or not step["completed_ms"] <= after <= start:
            return report
        tiers[step["to"]].append(metrics(start,end))
    checks["resident_windows_covered"] = all(
        bool(windows) and all(all(v is not None for v in w.values()) for w in windows)
        for windows in tiers.values())
    for tier, windows in tiers.items():
        report["tiers"][tier] = {"windows": windows, "drift": {
            key: {"first_median": vals[0], "last_median": vals[-1],
                  "last_minus_first": vals[-1]-vals[0], "max_minus_min": max(vals)-min(vals)}
            for key in windows[0] if all(w[key] is not None for w in windows)
            for vals in [[w[key]["median"] for w in windows]]
        } if windows else {}}
    if all(checks.values()):
        report["status"] = "OBSERVED"
    return report
