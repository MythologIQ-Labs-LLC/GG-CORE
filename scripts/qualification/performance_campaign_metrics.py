"""Model-free #154/#156 per-wave measurement and paired descriptive statistics."""
import re
from hashlib import sha256
from struct import pack
from statistics import median

from host_load_sampler import external_load

LIMIT = 2**63
OUTCOMES = {"ok", "refused", "cancelled", "deadline", "failed"}
VERDICTS = {"PASS", "FAIL", "NOT_RUN"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def integer(value, minimum=0, maximum=LIMIT - 1):
    return type(value) is int and minimum <= value <= maximum


def fields(obj, expected, reason):
    require(isinstance(obj, dict) and set(obj) == set(expected.split()), reason)


def label(value):
    return isinstance(value, str) and bool(re.fullmatch(r"[A-Za-z0-9_.:-]{1,96}", value))


def optional_integer(value, minimum=0):
    return value is None or integer(value, minimum)


def prefix_fingerprints(ids):
    """Offline synthetic native-trace helper; never obtains or exports raw IPC token IDs."""
    h=sha256(b"GGCORE-GREEDY-PREFIX-V1"+bytes([0]))
    out=[]
    for token in ids:
        require(integer(token,0,2**32-1),"invalid native token identifier")
        h.update(pack("<I",token))
        out.append(h.hexdigest())
    return out


def summarize(values):
    # Never imply a stable tail estimate from ten observations.
    return {"n": len(values), "min": min(values), "median": median(values), "max": max(values)} if values else None


def window(wave, cell, host, slack_ms, request_ids):
    fields(wave, "wave before after requests start_state reload_ns", "wave fields")
    require(wave["start_state"] == cell["mode"] and
            (wave["reload_ns"] is None if cell["mode"]=="warm" else integer(wave["reload_ns"],1)),
            "wave thermal/load-state evidence missing")
    require(integer(wave["wave"], 1), "invalid wave")
    before, after = wave["before"], wave["after"]
    require(isinstance(before, dict) and isinstance(after, dict), "missing host window")
    f = before.get("qpcFrequency")
    lo, hi = before.get("qpc"), after.get("qpc")
    require(integer(f, 1) and f == after.get("qpcFrequency") and integer(lo)
            and integer(after.get("qpcFrequency"), 1) and integer(hi) and lo < hi, "invalid QPC window")
    require(integer(before.get("logicalCpus"),1) and integer(after.get("logicalCpus"),1) and
            before.get("logicalCpus") == after.get("logicalCpus") == host["logical_cpus"],
            "host logical CPU mismatch")
    rows = wave["requests"]
    require(isinstance(rows, list) and len(rows) == cell["concurrency"], "incomplete wave")
    checked, slots = [], set()
    for row in rows:
        fields(row, "slot id start_qpc end_qpc first_text_qpc outcome failure_code quality "
               "accepted_tokens completion_tokens truncated native_method native_ttft_ns prefill_ns decode_ns "
               "prefill_tokens decode_commits greedy_prefix_sha256",
               "request fields")
        slot, rid = row["slot"], row["id"]
        require(integer(slot, 1, cell["concurrency"]) and slot not in slots, "duplicate/invalid slot")
        require(label(rid) and rid not in request_ids, "duplicate/invalid request identity")
        slots.add(slot)
        request_ids.add(rid)
        start, end, first = row["start_qpc"], row["end_qpc"], row["first_text_qpc"]
        require(integer(start) and integer(end) and lo <= start < end <= hi, "request outside wave")
        require(first is None or (integer(first) and start < first <= end), "invalid first text")
        require(row["outcome"] in OUTCOMES and row["quality"] in VERDICTS, "invalid request verdict")
        require((row["failure_code"] is None if row["outcome"] == "ok" else label(row["failure_code"])),
                "invalid failure code")
        require(all(optional_integer(row[k], 0 if k in {"completion_tokens","prefill_tokens","decode_commits"} else 1)
                    for k in ("accepted_tokens", "completion_tokens", "native_ttft_ns", "prefill_ns", "decode_ns", "prefill_tokens", "decode_commits")),
                "invalid native metric")
        require(row["truncated"] is None or type(row["truncated"]) is bool, "invalid truncation observation")
        for k in ("native_ttft_ns", "prefill_ns", "decode_ns"):
            require(row[k] is None or row[k]*f <= (end-start)*10**9, "native duration exceeds client request window")
        method = row["native_method"]
        require(method in {"request-trace", "serial-phase-delta", "unmeasured"}, "native timing source")
        if method == "serial-phase-delta":
            require(cell["concurrency"] == 1 and row["native_ttft_ns"] is None,
                    "aggregate phases cannot prove concurrent attribution or native TTFT")
        if method == "unmeasured":
            require(all(row[k] is None for k in ("native_ttft_ns", "prefill_ns", "decode_ns", "prefill_tokens", "decode_commits")),
                    "unmeasured native metrics must be null")
        prefixes = row["greedy_prefix_sha256"]
        require(prefixes is None or (isinstance(prefixes, list) and len(prefixes)<=65536
                and len(prefixes)==row["completion_tokens"] and all(isinstance(h,str) and re.fullmatch(r"[0-9a-f]{64}",h) for h in prefixes)),
                "invalid native greedy prefix fingerprints")
        checked.append(dict(row, client_total_ms=(end-start)*1000/f,
                            client_first_text_ms=None if first is None else (first-start)*1000/f))
    first_start = min(r["start_qpc"] for r in checked)
    last_end = max(r["end_qpc"] for r in checked)
    require((first_start-lo)*1000 <= slack_ms*f and (hi-last_end)*1000 <= slack_ms*f,
            "host window exceeds predeclared bracket slack")
    # A claimed concurrent wave must have an interval where all clients were active.
    require(max(r["start_qpc"] for r in checked) < min(r["end_qpc"] for r in checked),
            "concurrency not evidenced by overlapping requests")
    result = external_load(before, after, {"daemon"}, ("daemon",))
    require(not result["reasons"], "invalid host counters")
    total, external = result["totalTicks"], result["busyTicks"] - result["excludedTicks"]
    require(integer(total, 1) and integer(external) and external <= total, "invalid external CPU accounting")
    daemon_begin = next(p for p in before["processes"] if p["role"]=="daemon")
    daemon_end = next(p for p in after["processes"] if p["role"]=="daemon")
    daemon_pid=daemon_begin["pid"]
    require(integer(daemon_pid,1), "invalid daemon PID")
    return checked, (lo, hi, f, total, external, daemon_pid, daemon_begin["cpuTicks"], daemon_end["cpuTicks"])


def sample_gaps(row, case):
    reasons = []
    if row["outcome"] != "ok":
        reasons.append("request-failure")
    if row["quality"] != "PASS":
        reasons.append("quality-not-pass")
    if row["accepted_tokens"] != case["expected_input_tokens"]:
        reasons.append("accepted-token-count-unmeasured-or-mismatch")
    if row["truncated"] is None:
        reasons.append("input-truncation-unmeasured")
    elif row["truncated"]:
        reasons.append("input-truncated")
    if case["model"].startswith("G"):
        if row["completion_tokens"] is None or not 0 < row["completion_tokens"] <= case["max_output_tokens"]:
            reasons.append("completion-count-unmeasured-or-outside-budget")
        if row["client_first_text_ms"] is None:
            reasons.append("client-first-text-unmeasured")
        if any(row[k] is None for k in ("native_ttft_ns", "prefill_ns", "decode_ns", "prefill_tokens", "decode_commits")):
            reasons.append("native-phase-or-ttft-unmeasured")
        if case["greedy"] and row["greedy_prefix_sha256"] is None:
            reasons.append("greedy-native-prefix-unmeasured")
    return reasons


def pair(cpu, cuda, case):
    """Identically planned wave/slot rows only; no parity threshold or winner."""
    if not case["greedy"]:
        return {"status": "HOLD", "reason": "greedy-comparator-not-predeclared"}
    if cpu["resolved_threads"] != cuda["resolved_threads"]:
        return {"status": "HOLD", "reason": "resolved-thread-count-mismatch"}
    ca, ga = cpu["samples"], cuda["samples"]
    require(len(ca) == len(ga), "pair sample count mismatch")
    if any(a["accepted_tokens"] != b["accepted_tokens"] for a, b in zip(ca, ga)):
        return {"status": "HOLD", "reason": "accepted-input-token-count-mismatch"}
    ratios = [a["client_total_ms"]/b["client_total_ms"] for a, b in zip(ca, ga)]
    prefixes = []
    for a, b in zip(ca, ga):
        x, y = a["greedy_prefix_sha256"], b["greedy_prefix_sha256"]
        if x is not None and y is not None:
            common = next((i for i, (u, v) in enumerate(zip(x, y)) if u != v), min(len(x), len(y)))
            prefixes.append({"common_tokens": common, "cpu_tokens": len(x), "cuda_tokens": len(y),
                             "exact_equal": x == y})
    return {"status": "DESCRIPTIVE_MATCH_ONLY", "cpu_to_cuda_client_latency_ratio": summarize(ratios),
            "matched_samples": len(ratios), "greedy_prefixes": prefixes if case["greedy"] else [],
            "parity": "OWNER_TOLERANCE_NOT_SET"}
