"""Run only on a dedicated, idle Qwen4 development daemon with slot telemetry."""
import json
import os
from pathlib import Path
import sys
import time

import journey_cli as cli


def request(binary, args):
    result = cli.invoke(binary, os.environ, args, timeout=15)
    if result.returncode:
        raise cli.JourneyError("cli-failed")
    return json.loads(result.stdout)


def run(binary):
    def sample():
        status = request(binary, ["status", "--json"])
        r = status["resources"]
        slot, limit = r["admission_slots_used"], r["admission_slots_limit"]
        budget = r["memory_limit_bytes"], r["memory_utilization_percent"]
        queue = status["scheduler"]["queue_depth"]
        if (type(slot) is not int or slot not in (0, 1) or type(limit) is not int or limit != 1
                or type(queue) is not int or queue < 0 or type(budget[0]) is not int or budget[0] <= 0
                or type(budget[1]) not in (int, float) or not 0 < budget[1] <= 100):
            raise cli.JourneyError("invalid-accounting")
        return slot, queue, budget

    models = cli.list_models(binary, os.environ)
    baseline = sample()
    if set(models) != {"qwen4"} or models["qwen4"][1] != "ready" or baseline[:2] != (0, 0):
        raise cli.JourneyError("expected-idle-qwen4")
    with cli.held_stream(binary, os.environ, "qwen4") as client:
        if sample()[0] != 1 or client.poll() is not None:
            raise cli.JourneyError("active-slot-not-observed")
        start = time.monotonic()
    consecutive = 0
    while consecutive < 2:
        time.sleep(0.25)
        consecutive = consecutive + 1 if sample() == baseline else 0
        elapsed = time.monotonic() - start
        if elapsed > 15:
            raise cli.JourneyError("accounting-not-restored")
    reply = request(binary, ["infer", "--model", "qwen4", "--prompt", "Say ready.",
                             "--chat-template", "qwen4-nothink", "--max-tokens", "16", "--json"])
    if (reply.get("finish_reason") not in ("stop", "length")
            or not isinstance(reply.get("output"), str) or not reply["output"].strip()
            or type(reply.get("completion_tokens")) is not int or not 1 <= reply["completion_tokens"] <= 16
            or cli.list_models(binary, os.environ) != models or sample() != baseline):
        raise cli.JourneyError("recovery-inference-failed")
    return {"accounting_restored_ms": round(elapsed * 1000), "followup": "PASS"}


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python probe_qwen4_cancel.py PATH_TO_CLI")
    try:
        print(json.dumps(run(Path(sys.argv[1]).resolve(strict=True))))
    except cli.JourneyError as error:
        sys.exit(str(error))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        sys.exit("invalid CLI response or missing telemetry")
