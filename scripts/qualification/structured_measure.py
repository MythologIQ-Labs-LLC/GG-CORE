#!/usr/bin/env python3
"""Structured inference: measured scratch memory and active stop latency (#315).

Runs on one installed, manifest-pinned Windows package and one GGUF model
(``model_a`` of the spec). A schema with one legal document forces a long
constrained decode, so every stop below lands while the native task runs:

- memory: OS private bytes of the daemon, sampled every 5 ms during complete
  requests, against the warm idle value and the 64 MiB accounting allowance;
- cancel: time from writing ``cancel_request`` to reading the terminal refusal;
- deadline: time past ``timeout_ms`` until the terminal refusal is read.

Both times are what a caller sees (reads poll every 5 ms), not the time the
native task took to stop. Memory covers these two schemas, one model, one
request at a time.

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
from structured_stop_trace import check_trace, trace

ALLOWANCE = 64 * 1024 * 1024  # STRUCTURED_SCRATCH_BYTES in scheduler/worker_structured.rs
FEATURE = "structured_inference_v1"
CANCEL_DELAY_S, DEADLINE_MS, CANCELS, DEADLINES, MEMORY_RUNS = 1.0, 1500, 10, 5, 3
FIELDS = [f"field-{i:02d}" for i in range(16)]
DOCUMENT = {name: f"the-quick-brown-fox-jumps-over-the-lazy-dog-{i:04d}"
            for i, name in enumerate(FIELDS)}
SCHEMA = {"type": "object", "required": FIELDS, "additionalProperties": False,
          "properties": {k: {"type": "string", "enum": [v]} for k, v in DOCUMENT.items()}}
# A wider grammar for the memory run: 16 fields, each one of 16 literals (about 11 KiB of schema).
WIDE = {"type": "object", "required": FIELDS, "additionalProperties": False,
        "properties": {k: {"type": "string", "enum": [
            f"the-quick-brown-fox-jumps-over-dog-{i:02d}-{j:02d}" for j in range(16)]}
            for i, k in enumerate(FIELDS)}}
PROMPT = "Return the JSON object."


def request(ident, model, timeout_ms=120000, schema=SCHEMA):
    params = {"max_tokens": 2048, "temperature": 0.0, "top_p": 1.0, "top_k": 1,
              "timeout_ms": timeout_ms}
    return {"type": "structured_inference_request", "request_id": ident, "model_id": model,
            "prompt": PROMPT, "schema_json": json.dumps(schema), "parameters": params}


def completed(reply, ident, schema=SCHEMA):
    """A complete response whose document the schema admits; its token count."""
    outcome = reply.get("outcome") if isinstance(reply.get("outcome"), dict) else {}
    require(reply.get("type") == "structured_inference_response"
            and reply.get("request_id") == ident and outcome.get("status") == "complete",
            "structured-not-complete")
    try:
        document = json.loads(outcome.get("json"), object_pairs_hook=unique_pairs)
    except (ValueError, TypeError):
        document = None
    tokens, allowed = outcome.get("tokens_generated"), schema["properties"]
    require(isinstance(document, dict) and set(document) == set(allowed)
            and all(v in allowed[k]["enum"] for k, v in document.items())
            and type(tokens) is int and tokens > 0, "structured-document")
    return tokens


def run_complete(pipe, ident, model, schema=SCHEMA):
    start = time.perf_counter()
    pipe.send(request(ident, model, schema=schema))
    tokens = completed(pipe.recv(300), ident, schema)
    return {"ms": round((time.perf_counter() - start) * 1000, 1), "tokens": tokens}


def measure_memory(env, model, read):
    """Daemon memory above loaded idle across the first and later complete requests.

    The verdict uses the OS lifetime peak commit, which needs no sampling. It is an
    upper bound: it also counts first-use setup and any peak reached while loading.
    """
    with Pipe(env) as pipe:
        pipe.auth(env, FEATURE)
        loaded = read()
        with Sampler(read) as cold:
            first = run_complete(pipe, 1, model)
        time.sleep(1)
        idle = read()
        with Sampler(read) as warm:
            runs = [run_complete(pipe, 2 + i, model) for i in range(MEMORY_RUNS)]
            wide = run_complete(pipe, 9, model, WIDE)
        after = read()
        pipe.quiet()
    spent = sum(r["ms"] for r in [first, wide] + runs)
    require(cold.count + warm.count >= spent / 20, "memory-sample-density")
    bound = after["peak_commit"] - loaded["private"]
    sampled = max(cold.peak["private"], warm.peak["private"]) - loaded["private"]
    return {"loaded_idle": loaded, "warm_idle": idle, "after": after, "first_request": first,
            "requests": runs, "wide_schema_request": wide, "samples": cold.count + warm.count,
            "sampled_peak_above_loaded_bytes": sampled, "allowance_bytes": ALLOWANCE,
            "sampled_warm_peak_above_warm_idle_bytes": warm.peak["private"] - idle["private"],
            "os_peak_commit_above_loaded_bytes": bound, "within_allowance": bound <= ALLOWANCE}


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
        frames, stamps = [], {}
        for _ in range(1 + cancel):  # the acknowledgement and the terminal come in either order
            frames.append(pipe.recv(60))
            stamps[frames[-1].get("type")] = time.perf_counter()
        terminal = [f for f in frames if f.get("type") == "structured_inference_response"]
        acks = [f for f in frames if f.get("type") == "cancel_response"]
        require(len(terminal) == 1 and len(acks) == int(cancel), "stop-frames")
        elapsed = (stamps["structured_inference_response"] - sent) * 1000
        require(not cancel or (acks[0].get("request_id") == ident
                               and acks[0].get("cancelled") is True), "cancel-ack")
        refused(terminal[0], "structured", ident, "cancelled" if cancel else "deadline_exceeded")
        run_complete(pipe, ident + 1000, model)
        pipe.quiet()
    return round(elapsed if cancel else elapsed - DEADLINE_MS, 1)


def summary(values):
    return {"values_ms": values, "min_ms": min(values), "median_ms": statistics.median(values),
            "max_ms": max(values)}


def measure(journey, receipt):
    model, env = journey.a["id"], journey.env
    read = lambda: counters(int(journey.daemon._handle))  # noqa: E731
    receipt["memory"] = measure_memory(env, model, read)
    receipt["cancel"] = dict(summary([stop_once(env, model, 100 + i, True)
                                      for i in range(CANCELS)]), delay_ms=CANCEL_DELAY_S * 1000)
    receipt["deadline"] = dict(summary([stop_once(env, model, 200 + i, False)
                                        for i in range(DEADLINES)]), timeout_ms=DEADLINE_MS)
    receipt.update(recoveries=CANCELS + DEADLINES, read_poll_ms=5)


def verdict(receipt):
    if not all(k in receipt for k in ("memory", "cancel", "deadline", "stop_trace")):
        return "FAIL"
    return "PASS" if receipt["memory"]["within_allowance"] else "REVIEW"


def run(args, receipt):
    require(not args.daemon_log.exists() or args.daemon_log.stat().st_size == 0,
            "daemon-log-not-fresh")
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
    tokens = receipt["memory"]["first_request"]["tokens"]
    receipt["stop_trace"] = check_trace(trace(args.daemon_log), CANCELS, DEADLINES, tokens,
                                        {True: CANCEL_DELAY_S * 900, False: DEADLINE_MS * 0.9})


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
