#!/usr/bin/env python3
"""Qwen4 functional acceptance through the packaged CLI (#289). DEV-RUN only.

One resident split-GGUF model, one request at a time, a configured context
(default 8K): load, generation, reasoning, greedy repeatability, multi-turn,
a long prompt, streaming, cancellation and refusal recovery, status, unload
with GPU reclamation, then a daemon restart and inference. Not
qualification evidence: it does not replace the native gate, and output
parity against the reference is `qwen4_reference_compare.py`.
"""
import argparse
import json
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from journey_cli import JourneyError
from qwen4_steps import Run, gpu_used_mib
from standalone_journey import client_env
from qwen4_stage import capture, reclamation

STEP_ERRORS = (JourneyError, ValueError, KeyError, OSError, subprocess.SubprocessError)
PHASE = re.compile(r"^load-phase: (\S+) (\d+) ms(?: (\d+) bytes (\d+) MiB/s)?")


def daemon_env(a):
    return {"GG_CORE_N_CTX": str(a.n_ctx), "GG_CORE_MAX_CONTEXT": str(a.n_ctx),
            "GG_CORE_MAX_CONTEXT_TOKENS": str(a.n_ctx), "GG_CORE_N_GPU_LAYERS": str(getattr(a, "n_gpu_layers", 99)),
            "GG_CORE_MOE_EXPERTS": getattr(a, "moe_experts", "cpu"), "GG_CORE_MAX_CONCURRENT": "1",
            "GG_CORE_N_THREADS": "0", "GG_CORE_MAX_TOTAL_MEMORY": str(a.max_total_memory)}


def steps_for(run, n_ctx):
    return [("serve", run.serve), ("generate", run.generate), ("reasoning", run.reasoning),
            ("repeat", run.repeat), ("multi_turn", run.multi_turn),
            ("long_prompt", lambda: run.long_prompt(n_ctx)), ("stream", run.stream),
            ("cancel", run.cancel), ("refused_recovery", run.refused_recovery),
            ("status", run.status), ("unload", run.unload), ("restart", run.restart)]


def load_phases(log):
    """`load-phase:` lines the daemon printed, in order."""
    phases = []
    for line in Path(log).read_text(encoding="utf-8", errors="replace").splitlines():
        m = PHASE.match(line.strip())
        if m:
            phases.append({"phase": m[1], "ms": int(m[2]),
                           "bytes": int(m[3]) if m[3] else None, "mib_s": int(m[4]) if m[4] else None})
    return phases


def run_steps(run, steps, receipt):
    for name, fn in steps:
        try:
            fn()
            receipt["steps"][name] = "PASS"
        except STEP_ERRORS as exc:
            # Keep a stable diagnostic without copying native stderr or local paths.
            reason = type(exc).__name__
            if isinstance(exc, JourneyError):
                code = str(exc).split(":", 1)[0]
                if re.fullmatch(r"[a-z0-9_-]{1,100}", code):
                    reason = code
            receipt["steps"][name] = "FAIL:" + reason
            if name in ("serve", "restart"):
                break
        finally:
            run.sample("after_" + name)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--model", required=True, help="first split file, relative to the binary dir")
    p.add_argument("--n-ctx", type=int, default=8192)
    # Weights of both split files (~37.3 GB) plus working memory; the default
    # cap (50% of RAM) is below the logical model size on a 64 GB host.
    p.add_argument("--max-total-memory", type=int, default=48 << 30)
    p.add_argument("--receipt", required=True, type=Path)
    p.add_argument("--daemon-log", required=True, type=Path)
    a = p.parse_args(argv)
    if a.receipt.resolve() == a.daemon_log.resolve():
        p.error("use distinct receipt and daemon log paths")
    if a.daemon_log.exists() or a.daemon_log.is_symlink():
        p.error("use a fresh daemon log path to avoid mixing runs")
    try:
        output = a.receipt.open("x", encoding="utf-8")
    except OSError as exc:
        p.error(f"cannot create fresh receipt: {exc}")
    with output:
        receipt = {"schema": "gg-core-qwen4-functional-dev-v2", "classification": "DEV-RUN",
                   "n_ctx": a.n_ctx, "daemon_env": daemon_env(a), "steps": {}, "verdict": "FAIL"}
        try:
            receipt["phase"] = "create-log"
            a.daemon_log.touch(exist_ok=False)
            execute(a, receipt)
        except STEP_ERRORS as exc:
            receipt["verdict"] = "FAIL"
            receipt["runner_error"] = type(exc).__name__
        finally:
            output.write(json.dumps(receipt, indent=2) + "\n")
        summary = {k: receipt[k] for k in ("verdict", "steps", "stage_error", "runner_error",
                                         "shutdown_error", "phase") if k in receipt}
        print(json.dumps(summary, indent=2))
        return 0 if receipt["verdict"] == "PASS" else 1


def execute(a, receipt):
    receipt["phase"] = "stage-before"
    binary = a.binary.resolve()
    if not capture(receipt, binary, "before"):
        return
    receipt["phase"] = "setup"
    with tempfile.TemporaryDirectory(prefix="ggqwen4-") as temp:
        env = dict(client_env(temp), GGQ_TEMP=temp)
        run = Run(binary, a.model, "qwen4", receipt["daemon_env"], env, a.daemon_log)
        run.r["memory"]["before_serve"] = {"gpu_used_mib": gpu_used_mib()}
        steps = steps_for(run, a.n_ctx)
        try:
            receipt["phase"] = "journey"
            run_steps(run, steps, receipt)
        finally:
            try:
                run.stop()
            except STEP_ERRORS as exc:
                receipt["shutdown_error"] = type(exc).__name__
            finally:
                receipt.update(run.r)
            time.sleep(5)
            run.r["memory"]["after_stop"] = {"gpu_used_mib": gpu_used_mib()}
    receipt["phase"] = "collect"
    receipt["load_phases"] = load_phases(a.daemon_log)
    stable = capture(receipt, binary, "after")
    receipt["gpu_reclamation"] = reclamation(receipt)
    passed = [v == "PASS" for v in receipt["steps"].values()]
    valid = stable and "shutdown_error" not in receipt and receipt["gpu_reclamation"]["verdict"] == "PASS"
    receipt["verdict"] = "PASS" if valid and len(passed) == len(steps) and all(passed) else "FAIL"
    receipt["phase"] = "complete"


if __name__ == "__main__":
    sys.exit(main())
