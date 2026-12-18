"""Compare two status --json snapshots from one isolated, uninterrupted daemon.
Usage: python gguf_phase_delta.py before.json after.json
Host durations exclude sampling and are not synchronized GPU kernel timings.
"""
import json
import sys


def delta(before, after):
    if not isinstance(before, dict) or not isinstance(after, dict):
        raise ValueError("invalid status")
    old = before.get("gguf_phase_totals", {})
    new = after.get("gguf_phase_totals")
    if not isinstance(old, dict) or not isinstance(new, dict):
        raise ValueError("phase telemetry unavailable")
    for snapshot in (before, after):
        if type(snapshot.get("uptime_secs")) is not int or snapshot["uptime_secs"] < 0:
            raise ValueError("missing or invalid uptime")
    if after["uptime_secs"] < before["uptime_secs"]:
        raise ValueError("daemon restarted")

    required = {"prefill_ns_total", "prefill_tokens_total"}
    kv = {"prefill_kv_samples_total", "prefill_kv_span_total", "prefill_context_positions_total"}
    for counters in (old, new):
        if counters and not required.issubset(counters):
            raise ValueError("incomplete prefill snapshot")
        # KV counters appear together, or not at all for recurrent/hybrid models.
        if len(kv & counters.keys()) not in (0, len(kv)):
            raise ValueError("incomplete KV snapshot")
        if ("decode_ns_total" in counters) != ("decode_commits_total" in counters):
            raise ValueError("incomplete decode snapshot")

    def change(name):
        key = name + "_total"
        a, b = old.get(key, 0), new.get(key, 0)
        if type(a) is not int or type(b) is not int or not 0 <= a <= b:
            raise ValueError("invalid or reset counter")
        return b - a

    samples = change("prefill_kv_samples")
    span = change("prefill_kv_span")
    capacity = change("prefill_context_positions")
    # Recurrent and hybrid models record no KV samples; report that as None.
    if capacity < samples or span > capacity or (not samples and (span or capacity)):
        raise ValueError("no valid KV observation")
    result = dict(samples=samples, mean_kv_span_positions=span / samples if samples else None,
                  mean_context_positions=capacity / samples if samples else None,
                  reused_tokens=change("prefix_reused_tokens"))
    for phase, unit in (("prefill", "tokens"), ("decode", "commits")):
        count = change(phase + "_" + unit)
        ns = change(phase + "_ns")
        if count and phase + "_ns_total" not in new:
            raise ValueError("missing timing")
        result[phase + "_" + unit] = count
        result[phase + "_host_ms"] = ns / 1e6
    return result


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: gguf_phase_delta.py BEFORE AFTER")
    with open(sys.argv[1], encoding="utf-8-sig") as first, open(sys.argv[2], encoding="utf-8-sig") as last:
        print(json.dumps(delta(json.load(first), json.load(last)), indent=2))
