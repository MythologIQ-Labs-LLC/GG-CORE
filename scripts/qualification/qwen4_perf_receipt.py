"""Read only the timed CLI request's tagged terminal record, and the daemon's native
phase counters around it (#289)."""
import json

from journey_cli import JourneyError


def counts(stream, tag, limit):
    prefix = b"gg-core-stream:" + tag.encode("ascii") + b":"
    stream.seek(0)
    record = None
    for line in stream:
        if line.startswith(prefix):
            if record is not None:
                raise JourneyError("perf-stream-receipt")
            record = line[len(prefix):]
    try:
        data = json.loads(record or b"")
        prompt, generated = data["prompt_tokens"], data["completion_tokens"]
        if (data["finish_reason"] in ("stop", "length")
                and type(prompt) is int and prompt > 0
                and type(generated) is int and 0 < generated <= limit):
            return prompt, generated
    except (ValueError, TypeError, KeyError):
        pass
    raise JourneyError("perf-stream-receipt")


PHASES = ("prefill_tokens_total", "prefill_ns_total", "decode_commits_total", "decode_ns_total")


def phases(status_stdout):
    """Native GGUF phase counters from `status --json`, or None if any is missing."""
    try:
        totals = json.loads(status_stdout).get("gguf_phase_totals") or {}
    except (ValueError, AttributeError):
        return None
    if not isinstance(totals, dict):
        return None
    values = [totals.get(k) for k in PHASES]
    return dict(zip(PHASES, values)) if all(type(v) is int and 0 <= v < 2**64 for v in values) else None


def native_rates(before, after):
    """Daemon-measured prefill and decode rates between two counter snapshots.
    Excludes IPC, CLI start-up, sampling and text handling, unlike the stream timings."""
    if before is None or after is None:
        return None
    d = {k: after[k] - before[k] for k in PHASES}
    if any(v < 0 for v in d.values()):
        return None
    rate = lambda n, ns: round(n / (ns / 1e9), 2) if n > 0 and ns > 0 else None
    return {"prefill_tokens": d["prefill_tokens_total"], "prefill_ms": round(d["prefill_ns_total"] / 1e6, 1),
            "prefill_tok_s": rate(d["prefill_tokens_total"], d["prefill_ns_total"]),
            "decode_commits": d["decode_commits_total"], "decode_ms": round(d["decode_ns_total"] / 1e6, 1),
            "decode_tok_s": rate(d["decode_commits_total"], d["decode_ns_total"])}
