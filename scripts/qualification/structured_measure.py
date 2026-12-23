#!/usr/bin/env python3
"""Structured inference: measured scratch memory and active stop latency (#315).

Runs on one installed, manifest-pinned Windows package and one GGUF model
(``model_a`` of the spec). A schema with one legal document forces a long
constrained decode, so every stop below lands while the native task runs:

- memory: OS private bytes of the daemon, sampled every 5 ms during complete
  requests, against the warm idle value and the 64 MiB accounting allowance;
- cancel: time from writing ``cancel_request`` to the terminal refusal;
- deadline: time past ``timeout_ms`` until the terminal refusal.

The daemon's own stop trace (``GG_CORE_STOP_TRACE=1``) must show, for every
stop, the backend observing it in its decode phase and one worker release.
Latencies are observations: no threshold applies. Receipts hold no output text.
"""
import argparse
import json
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

import journey_cli as cli
from campaign_a_consolidated import Pipe, refused, require
from installed_runtime_pin import add_runtime_args, runtime_receipt
from journey_spec import input_record, verify_spec
from process_memory import Sampler, counters
from standalone_journey import Journey, client_env
from structured_cli_gate import unique_pairs

ALLOWANCE = 64 * 1024 * 1024  # STRUCTURED_SCRATCH_BYTES in scheduler/worker_structured.rs
FEATURE, RELEASE = "structured_inference_v1", "worker released after stop"
OBSERVED = "backend stop observed"
CANCEL_DELAY_S, DEADLINE_MS, CANCELS, DEADLINES, MEMORY_RUNS = 1.0, 1500, 10, 5, 3
FIELDS = [f"field-{i:02d}" for i in range(16)]
DOCUMENT = {name: f"the-quick-brown-fox-jumps-over-the-lazy-dog-{i:04d}"
            for i, name in enumerate(FIELDS)}
SCHEMA = {"type": "object", "required": FIELDS, "additionalProperties": False,
          "properties": {k: {"type": "string", "enum": [v]} for k, v in DOCUMENT.items()}}
PROMPT = "Return the JSON object."


def request(ident, model, timeout_ms=120000):
    params = {"max_tokens": 2048, "temperature": 0.0, "top_p": 1.0, "top_k": 1,
              "timeout_ms": timeout_ms}
    return {"type": "structured_inference_request", "request_id": ident, "model_id": model,
            "prompt": PROMPT, "schema_json": json.dumps(SCHEMA), "parameters": params}


def completed(reply, ident):
    """A complete response carrying exactly the one legal document; its token count."""
    outcome = reply.get("outcome") if isinstance(reply.get("outcome"), dict) else {}
    require(reply.get("type") == "structured_inference_response"
            and reply.get("request_id") == ident and outcome.get("status") == "complete",
            "structured-not-complete")
    try:
        document = json.loads(outcome.get("json"), object_pairs_hook=unique_pairs)
    except (ValueError, TypeError):
        document = None
    tokens = outcome.get("tokens_generated")
    require(document == DOCUMENT and type(tokens) is int and tokens > 0, "structured-document")
    return tokens


def run_complete(pipe, ident, model):
    start = time.perf_counter()
    pipe.send(request(ident, model))
    tokens = completed(pipe.recv(300), ident)
    return {"ms": round((time.perf_counter() - start) * 1000, 1), "tokens": tokens}


def measure_memory(env, model, read):
    """Private bytes above warm idle during complete requests, on one connection."""
    with Pipe(env) as pipe:
        pipe.auth(env, FEATURE)
        loaded = read()
        with Sampler(read) as cold:
            first = run_complete(pipe, 1, model)
        time.sleep(1)
        idle = read()
        with Sampler(read) as warm:
            runs = [run_complete(pipe, 2 + i, model) for i in range(MEMORY_RUNS)]
        after = read()
        pipe.quiet()
    delta = warm.peak["private"] - idle["private"]
    return {"loaded_idle": loaded, "warm_idle": idle, "after": after, "first_request": first,
            "first_request_private_delta": cold.peak["private"] - loaded["private"],
            "requests": runs, "samples": warm.count, "sampled_peak": warm.peak,
            "private_delta_bytes": delta, "allowance_bytes": ALLOWANCE,
            "os_peak_commit_moved_bytes": after["peak_commit"] - idle["peak_commit"],
            "within_allowance": delta <= ALLOWANCE}


def stop_once(env, model, ident, cancel):
    """One stop while the native task runs, then a complete request on the same connection."""
    with Pipe(env) as pipe:
        pipe.auth(env, FEATURE)
        sent = time.perf_counter()
        pipe.send(request(ident, model, 120000 if cancel else DEADLINE_MS))
        if cancel:
            time.sleep(CANCEL_DELAY_S)
            sent = time.perf_counter()
            pipe.send({"type": "cancel_request", "request_id": ident})
        frames = [pipe.recv(60)] + ([pipe.recv(60)] if cancel else [])
        elapsed = (time.perf_counter() - sent) * 1000
        terminal = [f for f in frames if f.get("type") == "structured_inference_response"]
        acks = [f for f in frames if f.get("type") == "cancel_response"]
        require(len(terminal) == 1 and len(acks) == int(cancel), "stop-frames")
        require(not cancel or (acks[0].get("request_id") == ident
                               and acks[0].get("cancelled") is True), "cancel-ack")
        refused(terminal[0], "structured", ident, "cancelled" if cancel else "deadline_exceeded")
        run_complete(pipe, ident + 1000, model)
        pipe.quiet()
    return round(elapsed if cancel else elapsed - DEADLINE_MS, 1)


def summary(values):
    return {"values_ms": values, "min_ms": min(values), "median_ms": statistics.median(values),
            "max_ms": max(values)}


def trace(log_path):
    """The daemon's own stop events, in order: backend observations and worker releases."""
    found = {OBSERVED: [], RELEASE: []}
    keys = ("phase", "done", "last_decode_ms", "cancel_flag", "deadline_passed", "overdue_ms",
            "run_ms", "dropped")
    for line in Path(log_path).read_text(encoding="utf-8", errors="replace").splitlines():
        if '"gg_core::stop"' not in line:
            continue
        try:
            fields = json.loads(line)["fields"]
            kind = fields["message"]
        except (ValueError, KeyError, TypeError):
            raise cli.JourneyError("stop-trace-line") from None
        if kind in found:
            found[kind].append({k: fields[k] for k in keys if k in fields})
    return {"observed": found[OBSERVED], "released": found[RELEASE]}


def check_trace(events):
    """Every stop was seen by the backend while decoding, and released its worker once."""
    stops = CANCELS + DEADLINES
    require(len(events["observed"]) == len(events["released"]) == stops, "stop-trace-count")
    floor = {True: CANCEL_DELAY_S * 900, False: DEADLINE_MS * 0.9}
    for index, (seen, event) in enumerate(zip(events["observed"], events["released"])):
        cancel = index < CANCELS
        require(seen.get("phase") == "decode" and type(seen.get("done")) is int
                and seen["done"] > 0 and seen.get("dropped") == 0, "stop-not-in-decode")
        require(type(event.get("run_ms")) is int and event["run_ms"] >= floor[cancel]
                and event.get("dropped") == 0, "stop-not-active")
        # A deadline may or may not also raise the cancel flag; a cancel never passes a deadline.
        require(event.get("deadline_passed") is (not cancel)
                and (not cancel or event.get("cancel_flag") is True), "stop-trace-cause")
    return events


def measure(journey, receipt):
    model, env = journey.a["id"], journey.env
    read = lambda: counters(int(journey.daemon._handle))  # noqa: E731
    receipt["memory"] = measure_memory(env, model, read)
    receipt["cancel"] = dict(summary([stop_once(env, model, 100 + i, True)
                                      for i in range(CANCELS)]), delay_ms=CANCEL_DELAY_S * 1000)
    receipt["deadline"] = dict(summary([stop_once(env, model, 200 + i, False)
                                        for i in range(DEADLINES)]), timeout_ms=DEADLINE_MS)
    receipt["recoveries"] = CANCELS + DEADLINES


def verdict(receipt):
    if not all(k in receipt for k in ("memory", "cancel", "deadline", "stop_trace")):
        return "FAIL"
    return "PASS" if receipt["memory"]["within_allowance"] else "REVIEW"


def run(args, receipt):
    spec = json.loads(args.spec.read_text(encoding="utf-8"))
    root = args.spec.parent.resolve()
    binary = verify_spec(spec, root)
    receipt.update(runtime_custody=runtime_receipt(args, binary, spec["source_commit"]),
                   inputs=input_record(spec), source_commit=spec["source_commit"])
    spec = dict(spec, daemon_env=dict(spec.get("daemon_env", {}), GG_CORE_STOP_TRACE="1"))
    with tempfile.TemporaryDirectory(prefix="gg-structured-measure-") as temp:
        journey = Journey(binary, spec, root, client_env(temp))
        journey.daemon_log, journey.receipt_path = args.daemon_log, args.receipt
        try:
            journey.identity()
            journey.serve()
            measure(journey, receipt)
        finally:
            journey.stop()
    receipt["stop_trace"] = check_trace(trace(args.daemon_log))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--spec", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--daemon-log", type=Path, required=True)
    add_runtime_args(parser)
    args = parser.parse_args()
    receipt = {"schema": "gg-core-structured-measure-v1", "status": "FAIL"}
    try:
        run(args, receipt)
    except cli.JourneyError as exc:
        receipt["error"] = str(exc)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError,
            subprocess.SubprocessError) as exc:
        receipt["error"] = type(exc).__name__
    receipt["status"] = "FAIL" if "error" in receipt else verdict(receipt)
    args.receipt.write_text(json.dumps(receipt, sort_keys=True) + "\n", encoding="utf-8")
    return 0 if receipt["status"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
