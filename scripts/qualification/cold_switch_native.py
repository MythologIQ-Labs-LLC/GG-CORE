"""#137 native cold-switch evidence: real GGUF A -> B -> A switches through `models switch`.

Usage: python cold_switch_native.py EXE RUN_DIR OUT_DIR LOW_GGUF HIGH_GGUF [ROUND_TRIPS]

One daemon (GG_ADAPTIVE_GPU_LAYERS layers on the GPU, default 0) under a Job Object memory cap, sampled every 250 ms by
job_memory_sampler.ps1 (private bytes, working set, job limit and job peak).
Each switch runs while a request on the source model is in flight, and the
harness polls readiness (`ready`, `models list`) throughout. Then it checks a
drain refusal, a failed target (truncated copy) with restore, and refusal
with no model resident. Nothing is simulated: every answer comes from a real
model, attributed by its greedy fingerprint.
"""
import argparse
import json
import os
import shutil
import sys
import threading
import time
from pathlib import Path

from adaptive_native_lib import Daemon, daemon_env, infer, sha256_file
import adaptive_native_measure as m
import d6_sampling as gpu
from cold_switch_report import summarise
import cold_switch_baseline as baseline

TOTAL = 4 << 30
HIGH_NAME, HIGH_TEMPLATE = os.environ.get(
    "GG_ADAPTIVE_HIGH", "smollm2-1.7b-instruct-q4_k_m.gguf:chatml").rsplit(":", 1)
LOW, HIGH = ("low", "qwen2.5"), ("high", HIGH_TEMPLATE)
STAGED = {"low": "models/qwen2.5-0.5b-instruct-q4_k_m.gguf", "high": f"models/{HIGH_NAME}"}
LONG_PROMPT = "Write a short story about a lighthouse keeper, in about 150 words."


def stage(run, low, high):
    (run / "models").mkdir(parents=True, exist_ok=True)
    for tier, src in (("low", low), ("high", high)):
        dst = run / STAGED[tier]
        digest = sha256_file(src)
        if not dst.exists():
            shutil.copyfile(src, dst)
        if sha256_file(dst) != digest:
            raise ValueError(f"staged model differs from supplied source: {tier}")
    return {t: sha256_file(run / p) for t, p in STAGED.items()}


def handle_of(d, model_id):
    listed = d.json("models", "list") or {}
    for entry in listed.get("models", []):
        if entry.get("model_id", entry.get("name")) == model_id:
            return entry.get("handle_id"), entry.get("state")
    return None, None


class Watch(threading.Thread):
    """Poll readiness and the model list until halted; keep every change."""

    def __init__(self, d):
        super().__init__(daemon=True)
        self.d, self.events, self.halt = d, [], threading.Event()
        self.finished = False

    def run(self):
        last = None
        while not self.halt.is_set():
            ready = self.d.cli("ready", timeout=30)["exit"] == 0
            listed = self.d.json("models", "list") or {}
            now = (ready, tuple(sorted((e.get("model_id"), e.get("state")) for e in listed.get("models", []))))
            if now != last:
                self.events.append({"t_ms": int(time.time() * 1000), "ready": ready, "models": list(now[1])})
                last = now
            time.sleep(0.2)
        self.finished = True


def in_flight(d, model, template):
    """Start a long request on the source; return the thread and its result box."""
    box = {}
    def request():
        box["client_started_ns"] = time.monotonic_ns()
        try:
            box.update(infer(d, model, template, LONG_PROMPT, 200))
        finally:
            box["client_finished_ns"] = time.monotonic_ns()

    t = threading.Thread(target=request)
    t.start()
    time.sleep(0.4)
    return t, box


def fields_of(result):
    return dict(line.split(": ", 1) for line in result["out"].splitlines() if ": " in line)


def status_after(d, fields):
    operation_id = fields.get("operation_id")
    if not operation_id:
        return None
    result = d.cli("models", "switch-status", operation_id)
    return {"operation_id": operation_id, "exit": result["exit"], "fields": fields_of(result)}


def switch(d, src, dst, wait_ms=30000, path=None):
    handle, _ = handle_of(d, src[0])
    t, box = in_flight(d, *src)
    began = int(time.time() * 1000)
    client_started_ns = time.monotonic_ns()
    r = d.cli("models", "switch", src[0], str(handle), path or STAGED[dst[0]], dst[0], "--wait-ms", str(wait_ms),
              timeout=600)
    client_finished_ns = time.monotonic_ns()
    completed = int(time.time() * 1000)
    t.join()
    fields = fields_of(r)
    after = {"to": infer(d, dst[0], dst[1], m.FINGERPRINT, 48),
             "from": infer(d, src[0], src[1], m.FINGERPRINT, 48)}
    return {"from": src[0], "to": dst[0], "began_ms": began, "completed_ms": completed,
            "client_started_ns": client_started_ns, "client_finished_ns": client_finished_ns, "exit": r["exit"], "ms": r["ms"], "fields": fields,
            "stderr": r["err"].strip()[-400:], "in_flight": box,
            "after": after, "status_after": status_after(d, fields)}


def failed_target(d, run):
    bad = run / "models/truncated-high.gguf"
    with open(run / STAGED["high"], "rb") as f, open(bad, "wb") as g:
        g.write(f.read(32 << 20))
    r = switch(d, LOW, HIGH, path="models/truncated-high.gguf")
    bad.unlink()
    return r


def drain_refusal(d):
    handle, _ = handle_of(d, "low")
    t, box = in_flight(d, *LOW)
    began = int(time.time() * 1000)
    client_started_ns = time.monotonic_ns()
    r = d.cli("models", "switch", "low", str(handle), STAGED["high"], "high", "--wait-ms", "1", timeout=300)
    client_finished_ns = time.monotonic_ns()
    completed = int(time.time() * 1000)
    t.join()
    fields = fields_of(r)
    low_after = infer(d, "low", "qwen2.5", m.FINGERPRINT, 48)
    return {"began_ms": began, "completed_ms": completed,
            "client_started_ns": client_started_ns, "client_finished_ns": client_finished_ns, "exit": r["exit"], "fields": fields, "err": r["err"].strip()[-400:], "in_flight": box,
            "low_after": low_after, "handle_before": handle, "handle_after": handle_of(d, "low"),
            "status_after": status_after(d, fields)}


def references(d, model, template):
    """Greedy outputs of the resident model, used to attribute later answers."""
    short = infer(d, model, template, m.FINGERPRINT, 48)
    long = infer(d, model, template, LONG_PROMPT, 200)
    return {"short": short["output"] if short["ok"] is True else None,
            "long": long["output"] if long["ok"] is True else None}


def journey(d, run, trips, empty_baseline=None):
    R = {"switches": [], "refs": {"low": references(d, *LOW)}}
    time.sleep(15)
    for trip in range(trips):
        R["switches"].append(switch(d, LOW, HIGH))
        if trip == 0:
            R["refs"]["high"] = references(d, *HIGH)
        R["switches"][-1]["probes_completed_ms"] = baseline.now_ms()
        time.sleep(20)
        R["switches"].append(switch(d, HIGH, LOW))
        R["switches"][-1]["probes_completed_ms"] = baseline.now_ms()
        time.sleep(20)
    R["drain_refusal"] = drain_refusal(d)
    R["failed_target"] = failed_target(d, run)
    time.sleep(10)
    requested = int(time.time() * 1000)
    R["unload"] = d.cli("models", "unload", "low", "--wait-ms", "30000")
    R["unload_timing"] = {"requested_ms": requested, "completed_ms": int(time.time() * 1000)}
    R["no_resident"] = {t: infer(d, t, tpl, m.FINGERPRINT, 16) for t, tpl in (LOW, HIGH)}
    if empty_baseline is not None:
        if R["unload"]["exit"] != 0:
            raise ValueError("baseline-final-unload-refused")
        empty_baseline["final_empty"] = baseline.empty_window(d)
    else:
        time.sleep(30)  # Collect the existing D6 post-unload observation window.
    return R


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("exe", "run", "out", "low", "high"):
        parser.add_argument(flag, type=Path)
    parser.add_argument("trips", type=int, nargs="?", default=3)
    parser.add_argument("--empty-baseline", action="store_true",
                        help="observe cold/warmed/final empty memory in the same daemon; requires fresh run directory")
    args = parser.parse_args()
    exe, run, out, low, high = (p.resolve() for p in (args.exe, args.run, args.out, args.low, args.high))
    trips = args.trips
    layers = gpu.gpu_layers()
    if trips < 1:
        raise ValueError("round trips must be positive")
    if args.empty_baseline:
        if (trips < 10 or run == out or run.is_relative_to(out) or out.is_relative_to(run)
                or any(p.is_relative_to(run) or p.is_relative_to(out) for p in (exe, low, high))
                or (run.exists() and any(run.iterdir()))
                or not HIGH_NAME.endswith(".gguf") or "/" in HIGH_NAME or "\\" in HIGH_NAME
                or ":" in HIGH_NAME):
            raise ValueError("baseline requires ten trips and fresh disjoint stage/output")
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        raise ValueError("output directory must be empty")
    digests = stage(run, low, high)
    result = {"exe": str(exe), "exe_sha256": sha256_file(exe), "models": digests, "limit_bytes": TOTAL,
              "n_gpu_layers": layers, "round_trips": trips, "collector_status": "INCOMPLETE"}
    record = {} if args.empty_baseline else None
    if record is not None:
        result["empty_baseline"] = record
    d = Daemon(run, exe, daemon_env("sw", TOTAL, layers), "switch")
    watch, vram = None, None
    try:
        d.start(None if args.empty_baseline else STAGED["low"], None if args.empty_baseline else "low", out)
        result["daemon_pid"] = d.proc.pid
        watch = Watch(d)
        vram = gpu.start_vram(d.proc.pid, watch.halt, layers)
        if record is not None:
            baseline.prepare(d, STAGED["low"], lambda: references(d, *LOW), record)
        result["load_ms"] = (record["journey_load"]["state"]["at_ms"] - record["journey_load"]["started_ms"]
                             if record is not None else d.wait_loaded("low"))
        if result["load_ms"] is None:
            raise ValueError("low model not loaded")
        watch.start()
        result.update(journey(d, run, trips, record))
        result["collector_status"] = "COMPLETE"
    finally:
        if watch is not None:
            watch.halt.set()
        try:
            result["vram"] = gpu.vram_receipt(vram)
        finally:
            if d.proc is not None:
                result["stop"] = d.stop()
            if watch is not None and watch.ident is not None:
                watch.join(timeout=65)
                result["readiness_poller_finished"] = watch.finished and not watch.is_alive()
                result["readiness"] = watch.events
            result["models_after"] = {t: sha256_file(run / p) for t, p in STAGED.items()}
            result["exe_sha256_after"] = sha256_file(exe)
            (out / "cold-switch.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    result["summary"] = summarise(out, result)
    (out / "cold-switch.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(json.dumps(result["summary"], indent=1))


if __name__ == "__main__":
    main()
