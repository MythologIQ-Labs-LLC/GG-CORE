"""Development only. Run against a dedicated, loaded daemon in its IPC environment.
python probe_qwen4_local.py PATH_TO_CLI MODEL_ID
Makes three requests. Reports client wall time including process startup and IPC.
"""
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

import check_local_status as local
import journey_cli as cli


def sample(binary, model):
    models = cli.list_models(binary, os.environ)
    if set(models) != {model} or models[model][1] != "ready":
        raise cli.JourneyError("expected one ready target model")
    status = local.read_status(binary)
    local.check(status)
    counts = status.get("requests")
    if not isinstance(counts, dict) or any(
            type(counts.get(k)) is not int or counts[k] < 0
            for k in ("total_requests", "tokens_generated")):
        raise cli.JourneyError("invalid request counters")
    r = status["resources"]
    return dict(handle=models[model][0], requests=counts["total_requests"],
                tokens=counts["tokens_generated"], rss_bytes=r["memory_rss_bytes"],
                cpu_percent=r["cpu_utilization_percent"], slots_used=r["admission_slots_used"])


def run(binary, model):
    local.read_status(binary)
    time.sleep(0.5)
    previous = initial = sample(binary, model)
    runs = []
    for number in (3, 5, 7):
        args = ["infer", "--model", model, "--prompt", f"Count from one to {number}.",
                "--max-tokens", "32", "--temperature", "0", "--chat-template",
                "qwen4-nothink", "--json", "--timeout-ms", "120000"]
        start = time.monotonic_ns()
        result = cli.invoke(binary, os.environ, args, timeout=135)
        elapsed = time.monotonic_ns() - start
        if result.returncode or elapsed <= 0:
            raise cli.JourneyError("inference failed or clock invalid")
        reply = json.loads(result.stdout)
        if not isinstance(reply, dict) or not isinstance(reply.get("output"), str) or not reply["output"].strip():
            raise cli.JourneyError("missing generated text")
        n = reply.get("completion_tokens")
        if type(n) is not int or not 1 <= n <= 32:
            raise cli.JourneyError("invalid completion count")
        time.sleep(0.5)
        after = sample(binary, model)
        if after["handle"] != previous["handle"]:
            raise cli.JourneyError("model handle changed")
        if after["requests"] != previous["requests"] + 1 or after["tokens"] != previous["tokens"] + n:
            raise cli.JourneyError("counter mismatch or competing traffic")
        runs.append(dict(client_ms=elapsed / 1e6, completion_tokens=n, after=after))
        previous = after
    return dict(initial=initial, runs=runs,
                median_client_ms=statistics.median(row["client_ms"] for row in runs))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: python probe_qwen4_local.py PATH_TO_CLI MODEL_ID")
    try:
        print(json.dumps(run(Path(sys.argv[1]).resolve(strict=True), sys.argv[2]), allow_nan=False))
    except cli.JourneyError as exc:
        sys.exit(str(exc))
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        sys.exit(str(exc) if type(exc) is ValueError else "CLI unavailable or response invalid")
