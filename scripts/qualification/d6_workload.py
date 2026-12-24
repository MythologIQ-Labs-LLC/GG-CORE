"""Read-only request-level workload supplement to d6_recheck (#50, #137).

Run python -B scripts/qualification/d6_workload.py DIRECTORY on an archived adaptive run
(the directory holding adaptive-native.json). From the flood window it reports client
turnaround (nearest rank), completed-request throughput and the peak number of client
requests in flight at once; from each tier receipt the serial request rate. Token throughput
is reported only when every counted request carries a token count, and CPU efficiency only
from the serial tier receipts, where the daemon CPU time across a request belongs to that
request alone. GPU time and retries are not recorded, so they stay unmeasured, as does
anything an older receipt lacks. A diagnostic only.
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


def token_total(rows):
    """(basis, tokens) on one basis for all rows, or (None, None) when any count is absent."""
    for basis in ("completion", "generated"):
        counts = [row["tokens"].get(basis) if isinstance(row.get("tokens"), dict) else None
                  for row in rows]
        if counts and all(type(c) is int and c >= 0 for c in counts):
            return basis, sum(counts)
    return None, None


def per_second(rows, span_ms):
    basis, total = token_total(rows)
    return None if basis is None else {"basis": basis, "tokens": total,
                                       "tokens_per_s": round(total * 1000 / span_ms, 3)}


def cpu(rows):
    """Daemon CPU per generated token over served serial requests; None unless every one has both."""
    busy_ms = sum(row["ms"] for row in rows)
    used = [row.get("daemon_cpu_ms") for row in rows]
    basis, total = token_total(rows)
    if not used or basis is None or total == 0 or busy_ms <= 0 or any(type(u) is not int or u < 0 for u in used):
        return None
    return {"cpu_ms": sum(used), "cpu_ms_per_token": round(sum(used) / total, 3),
            "cpu_per_wall": round(sum(used) / busy_ms, 3)}


def flood(rows):
    require(isinstance(rows, list) and rows)
    spans, served, turnaround, counted = [], 0, [], []
    for row in rows:
        ms = duration(row)
        require(type(row["t_ms"]) is int and row["tier"] in ("low", "high"))
        spans.append((row["t_ms"] - ms, row["t_ms"]))
        if row["ok"]:
            turnaround.append(ms)
            served += row["served_by_requested"] is True
            counted += [row] if row["served_by_requested"] is True else []
    span_ms = max(end for _, end in spans) - min(start for start, _ in spans)
    require(span_ms > 0)
    return {"requests": len(rows), "ok": len(turnaround), "failed": len(rows) - len(turnaround),
            "served_by_requested_tier": served, "span_ms": span_ms,
            "throughput_rps": round(served * 1000 / span_ms, 3),
            "peak_in_flight": peak_in_flight(spans), "tokens": per_second(counted, span_ms),
            "turnaround_ms": nearest_rank(turnaround) if turnaround else None}


def serial(out, data, name):
    raw = (out / f"receipt-{name}.json").read_bytes()
    require(sha256(raw).hexdigest() == data["measurements"][name]["receipt_sha256"])
    rows = parse(raw.decode("utf-8-sig"))["results"]
    require(isinstance(rows, list) and rows)
    busy = [duration(row) for row in rows]
    done = [row for row in rows if row["ok"]]
    require(sum(busy) > 0)
    return {"requests": len(rows), "ok": len(done), "busy_ms": sum(busy),
            "serial_rps": round(len(done) * 1000 / sum(busy), 3),
            "tokens": per_second(done, sum(busy)), "cpu": cpu(done)}


def unmeasured(flood_part, tiers):
    parts = [flood_part] + list(tiers.values())
    done = {"token_throughput": all(p["tokens"] for p in parts),
            "cpu_efficiency": all(t["cpu"] for t in tiers.values())}
    return [name for name in UNMEASURED if not done.get(name)]


def review(out):
    raw = (out / "adaptive-native.json").read_bytes()
    data = parse(raw.decode("utf-8-sig"))
    burst = flood(data["run"]["requests"])
    tiers = {name: serial(out, data, name) for name in ("low", "high")}
    return dict(classification="DEV-RUN", adaptive_sha256=sha256(raw).hexdigest(),
                flood=burst, tiers=tiers, unmeasured=unmeasured(burst, tiers))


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
