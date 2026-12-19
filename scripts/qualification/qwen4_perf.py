#!/usr/bin/env python3
"""Repeated Qwen4 performance samples through the packaged CLI (#289). DEV-RUN only.

Starts one daemon, then for each repetition measures, with greedy sampling:
time to first output and decode rate for a short prompt, and prefill time
for a long prompt (one output token). Token counts come from an identical
`--json` request (greedy output is repeatable). Samples daemon CPU, working
set, threads, GPU memory and the admission budget. Reports every repetition
and the median. Not qualification evidence.
"""
import argparse
import json
import statistics
import subprocess
import tempfile
import threading
import time
from pathlib import Path

import journey_cli as cli
from qwen4_functional import daemon_env
from qwen4_process import gpu_used_mib, process_metrics, process_sample
from qwen4_steps import FILLER, Run
from standalone_journey import client_env

STREAM_TIMEOUT_S = 1800
SHORT = "Write a 150-word story about a lighthouse keeper."


def stream_timing(run, extra, max_tokens):
    """Seconds to the first stdout byte and to the end of a streamed request."""
    args = [str(run.binary), "infer", "--model", run.id, "--max-tokens", str(max_tokens),
            "--temperature", "0", "--chat-template", "qwen4-nothink", "--stream"] + extra
    start = time.monotonic()
    proc = subprocess.Popen(args, env=run.env, cwd=str(run.binary.parent),
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    # A wait timeout alone cannot interrupt a blocked pipe read.
    expired = threading.Event()

    def interrupt():
        if proc.poll() is None:
            expired.set()
            proc.kill()

    timer = threading.Timer(STREAM_TIMEOUT_S, interrupt)
    try:
        timer.start()
        first = proc.stdout.read(1)
        ttft = time.monotonic() - start
        if first:
            mid = process_sample(run.daemon.pid), gpu_used_mib()
            while proc.stdout.read(65536):
                pass
        proc.wait()
        total = time.monotonic() - start
    finally:
        timer.cancel()
        if timer.ident is not None:
            timer.join()
        if proc.poll() is None:
            proc.kill()
        proc.wait()
        proc.stdout.close()
    if expired.is_set():
        raise cli.JourneyError("perf-stream-timeout")
    if proc.returncode or not first:
        raise cli.JourneyError("perf-stream-failed")
    return ttft, total, mid


def tokens(run, extra, max_tokens):
    out = cli.invoke(run.binary, run.env, ["infer", "--model", run.id, "--max-tokens", str(max_tokens),
                                           "--temperature", "0", "--chat-template", "qwen4-nothink",
                                           "--json"] + extra, timeout=1800)
    if out.returncode:
        raise cli.JourneyError("perf-json-failed")
    reply = json.loads(out.stdout)
    return reply["prompt_tokens"], reply["completion_tokens"]


def budget(run):
    out = cli.invoke(run.binary, run.env, ["status", "--json"], timeout=60)
    r = json.loads(out.stdout)["resources"] if out.returncode == 0 else {}
    return {k: r.get(k) for k in ("memory_limit_bytes", "memory_utilization_percent",
                                  "admission_slots_used", "admission_slots_limit")}


def one_rep(run, long_args):
    before = process_sample(run.daemon.pid)
    ttft, total, (mid, gpu_mid) = stream_timing(run, ["--prompt", SHORT], 256)
    p_short, c_short = tokens(run, ["--prompt", SHORT], 256)
    prefill_s, _, _ = stream_timing(run, long_args, 1)
    p_long, _ = tokens(run, long_args, 1)
    return {"ttft_s": round(ttft, 3), "short_total_s": round(total, 3),
            "short_prompt_tokens": p_short, "completion_tokens": c_short,
            "decode_tok_s": round((c_short - 1) / (total - ttft), 2) if c_short > 1 else None,
            "long_prompt_tokens": p_long, "long_ttft_s": round(prefill_s, 3),
            "prefill_tok_s": round(p_long / prefill_s, 1),
            "gpu_used_mib_during_decode": gpu_mid,
            "daemon_during_decode": process_metrics(before, mid)}


def medians(reps):
    keys = ("ttft_s", "decode_tok_s", "long_ttft_s", "prefill_tok_s")
    return {k: statistics.median(r[k] for r in reps) for k in keys if all(r[k] is not None for r in reps)}


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--model", required=True)
    p.add_argument("--n-ctx", type=int, default=8192)
    p.add_argument("--max-total-memory", type=int, default=48 << 30)
    p.add_argument("--reps", type=int, default=3)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--daemon-log", required=True, type=Path)
    a = p.parse_args(argv)
    if min(a.reps, a.n_ctx, a.max_total_memory) < 1:
        p.error("repetitions, context and memory must be positive")
    if a.out.resolve() == a.daemon_log.resolve():
        p.error("use distinct result and daemon log paths")
    if a.daemon_log.exists() or a.daemon_log.is_symlink():
        p.error("use a fresh daemon log path")
    try:
        output = a.out.open("x", encoding="utf-8")
    except OSError as exc:
        p.error(f"cannot create fresh result: {exc}")
    env_d = daemon_env(a)
    result = {"schema": "gg-core-qwen4-perf-dev-v1", "classification": "DEV-RUN", "n_ctx": a.n_ctx,
              "daemon_env": env_d, "planned_reps": a.reps, "reps": [], "verdict": "FAIL"}
    with output:
        try:
            a.daemon_log.touch(exist_ok=False)
            measure(a, env_d, result)
            stops = result["shutdowns"]
            if (len(result["reps"]) == a.reps and len(stops) == 1
                    and stops[0]["exit"] == 0 and stops[0]["forced_kill"] is False):
                result["median"] = medians(result["reps"])
                result["verdict"] = "PASS"
            else:
                result["runner_error"] = "unclean-or-missing-shutdown"
        except (cli.JourneyError, OSError, subprocess.SubprocessError, ValueError, KeyError,
                TypeError, ArithmeticError) as exc:
            result["runner_error"] = type(exc).__name__
            if isinstance(exc, cli.JourneyError) and str(exc) in ("perf-stream-timeout", "perf-stream-failed", "perf-json-failed"):
                result["runner_error"] = str(exc)
        finally:
            json.dump(result, output, indent=2, allow_nan=False)
            output.write("\n")
    print(json.dumps({k: result.get(k) for k in ("verdict", "runner_error", "median", "load_s")}, indent=2))
    return 0 if result["verdict"] == "PASS" else 1


def measure(a, env_d, result):
    result["gpu_before_serve_mib"] = gpu_used_mib()
    with tempfile.TemporaryDirectory(prefix="ggqwen4perf-") as temp:
        env = dict(client_env(temp), GGQ_TEMP=temp)
        run = Run(a.binary.resolve(), a.model, "qwen4", env_d, env, a.daemon_log)
        words = "".join(FILLER.format(n=n) for n in range(1, 1 + a.n_ctx // 16)).split()
        text = " ".join(words[: int(min(a.n_ctx * 0.5, 6000) / 1.4)])
        msgs = Path(temp) / "long.json"
        msgs.write_text(json.dumps([{"role": "user", "content": text + "\n\nSummarize."}]), encoding="utf-8")
        try:
            run.serve()
            result["load_s"] = run.r["loads"]
            result["budget_idle"] = budget(run)
            for _ in range(a.reps):
                result["reps"].append(one_rep(run, ["--messages", str(msgs)]))
            result["budget_after"] = budget(run)
            result["gpu_after_reps_mib"] = gpu_used_mib()
        finally:
            result["shutdowns"] = run.r.setdefault("shutdowns", [])
            run.stop()
            time.sleep(5)
            result["gpu_after_stop_mib"] = gpu_used_mib()


if __name__ == "__main__":
    raise SystemExit(main())
