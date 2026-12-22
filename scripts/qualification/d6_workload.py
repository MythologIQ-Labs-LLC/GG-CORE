"""Read-only request-level workload supplement to d6_recheck (#50, #137).

Run python -B scripts/qualification/d6_workload.py DIRECTORY on an archived adaptive run
(the directory holding adaptive-native.json). From the flood window it reports client
turnaround (nearest rank), completed-request throughput and the peak number of client
requests in flight at once; from each tier receipt the serial request rate. The receipt
records no token counts, CPU time, GPU time or retries, so token throughput, efficiency and
turnaround including retries stay unmeasured and are listed as such. A diagnostic only.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path

from adaptive_native_report import parse

UNMEASURED = ["token_throughput", "cpu_efficiency", "gpu_efficiency", "retries"]
# The completion stamp is wall-clock time, which Windows advances in ticks of up to 15.625 ms,
# then truncated to 1 ms; the duration is monotonic time rounded to 1 ms. A computed start can
# therefore precede the true one by about 17 ms (observed: up to 10 ms in the archived runs).
# Starts are moved later by this guard so that one client's consecutive requests never count
# as concurrent; the reported peak is conservative.
GUARD_MS = 18


def require(condition):
    if not condition:
        raise ValueError("inconsistent workload evidence")


def duration(row):
    ms = row["ms"]
    require(type(ms) in (int, float) and math.isfinite(ms) and ms >= 0)
    require(type(row["ok"]) is bool)
    return ms


def nearest_rank(values):
    ordered = sorted(values)
    return {f"p{p}": ordered[math.ceil(p * len(ordered) / 100) - 1] for p in (50, 95, 99)}


def peak_in_flight(spans):
    """Most requests open at one instant; a request ending at t does not overlap one starting at t."""
    spans = [(start + GUARD_MS, end) for start, end in spans if end - start > GUARD_MS]
    edges = sorted([(end, 0) for _, end in spans] + [(start, 1) for start, _ in spans])
    live = peak = 0
    for _, opening in edges:
        live += 1 if opening else -1
        peak = max(peak, live)
    return peak


def flood(rows):
    require(isinstance(rows, list) and rows)
    spans, served, turnaround = [], 0, []
    for row in rows:
        ms = duration(row)
        require(type(row["t_ms"]) is int and row["tier"] in ("low", "high"))
        spans.append((row["t_ms"] - ms, row["t_ms"]))
        if row["ok"]:
            turnaround.append(ms)
            served += row["served_by_requested"] is True
    span_ms = max(end for _, end in spans) - min(start for start, _ in spans)
    require(span_ms > 0)
    return {"requests": len(rows), "ok": len(turnaround), "failed": len(rows) - len(turnaround),
            "served_by_requested_tier": served, "span_ms": span_ms,
            "throughput_rps": round(served * 1000 / span_ms, 3),
            "peak_in_flight": peak_in_flight(spans),
            "turnaround_ms": nearest_rank(turnaround) if turnaround else None}


def serial(out, data, name):
    raw = (out / f"receipt-{name}.json").read_bytes()
    require(sha256(raw).hexdigest() == data["measurements"][name]["receipt_sha256"])
    rows = parse(raw.decode("utf-8-sig"))["results"]
    require(isinstance(rows, list) and rows)
    busy = [duration(row) for row in rows]
    done = sum(row["ok"] for row in rows)
    require(sum(busy) > 0)
    return {"requests": len(rows), "ok": done, "busy_ms": sum(busy),
            "serial_rps": round(done * 1000 / sum(busy), 3)}


def review(out):
    raw = (out / "adaptive-native.json").read_bytes()
    data = parse(raw.decode("utf-8-sig"))
    return dict(classification="DEV-RUN", adaptive_sha256=sha256(raw).hexdigest(),
                flood=flood(data["run"]["requests"]),
                tiers={name: serial(out, data, name) for name in ("low", "high")},
                unmeasured=UNMEASURED)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        result = review(parser.parse_args().directory)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, ArithmeticError, RecursionError):
        print('{"classification":"DEV-RUN","screen":"INVALID"}')
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
