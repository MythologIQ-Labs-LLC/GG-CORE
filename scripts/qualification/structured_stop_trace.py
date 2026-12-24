"""Reads the daemon's opt-in stop trace (``GG_CORE_STOP_TRACE=1``) for measurement gates."""
import json
from pathlib import Path

from journey_cli import JourneyError

OBSERVED, RELEASE = "backend stop observed", "worker released after stop"
KEYS = ("phase", "done", "last_decode_ms", "cancel_flag", "deadline_passed", "overdue_ms",
        "run_ms", "dropped", "queue_id")


def require(condition, code):
    if not condition:
        raise JourneyError(code)


def _event(line):
    try:
        event = json.loads(line)
        fields = dict(event["fields"])
        if "span" in event:
            fields["queue_id"] = event["span"]["queue_id"]
        kind = fields["message"]
    except (ValueError, KeyError, TypeError):
        raise JourneyError("stop-trace-line") from None
    kept = {k: fields[k] for k in KEYS if k in fields}
    require(all(v is None or type(v) in (int, float, bool) or (k == "phase" and type(v) is str)
                for k, v in kept.items()), "stop-trace-line")
    return kind, kept


def trace(log_path):
    """Backend stop observations and worker releases, each in the order written."""
    found = {OBSERVED: [], RELEASE: []}
    for line in Path(log_path).read_text(encoding="utf-8", errors="replace").splitlines():
        if '"gg_core::stop"' in line:
            kind, kept = _event(line)
            if kind in found:
                found[kind].append(kept)
    return {"observed": found[OBSERVED], "released": found[RELEASE]}


def check_trace(events, cancels, deadlines, tokens, floor):
    """Every stop was seen by the backend mid-decode and released that same worker once.

    ``tokens`` is what a complete run of the same request generates: a stop seen
    with fewer tokens done was seen before decoding finished. Cancels come first.
    """
    seen, released = events["observed"], events["released"]
    require(len(seen) == len(released) == cancels + deadlines, "stop-trace-count")
    for index, (backend, worker) in enumerate(zip(seen, released)):
        cancel = index < cancels
        require(type(backend.get("queue_id")) is int
                and backend["queue_id"] == worker.get("queue_id"), "stop-trace-pairing")
        require(backend.get("phase") == "decode" and type(backend.get("done")) is int
                and 0 < backend["done"] < tokens and backend.get("dropped") == 0
                and type(backend.get("last_decode_ms")) in (int, float), "stop-not-in-decode")
        require(type(worker.get("run_ms")) is int and worker["run_ms"] >= floor[cancel]
                and worker.get("dropped") == 0, "stop-not-active")
        # A deadline may or may not also raise the cancel flag; a cancel never passes a deadline.
        require(worker.get("deadline_passed") is (not cancel)
                and (not cancel or worker.get("cancel_flag") is True), "stop-trace-cause")
    return events
