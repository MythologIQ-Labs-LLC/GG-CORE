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
        if not dst.exists():
            shutil.copyfile(src, dst)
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


def in_flight(d, model, template):
    """Start a long request on the source; return the thread and its result box."""
    box = {}
    t = threading.Thread(target=lambda: box.update(infer(d, model, template, LONG_PROMPT, 200)))
    t.start()
    time.sleep(0.4)
    return t, box


def switch(d, src, dst, wait_ms=30000, path=None):
    handle, _ = handle_of(d, src[0])
    t, box = in_flight(d, *src)
    began = int(time.time() * 1000)
    r = d.cli("models", "switch", src[0], str(handle), path or STAGED[dst[0]], dst[0], "--wait-ms", str(wait_ms),
              timeout=600)
    t.join()
    fields = dict(line.split(": ", 1) for line in r["out"].splitlines() if ": " in line)
    return {"from": src[0], "to": dst[0], "began_ms": began, "exit": r["exit"], "ms": r["ms"], "fields": fields,
            "stderr": r["err"].strip()[-400:], "in_flight": box,
            "after": {"to": infer(d, dst[0], dst[1], m.FINGERPRINT, 48),
                      "from": infer(d, src[0], src[1], m.FINGERPRINT, 48)}}


def failed_target(d, run):
    bad = run / "models/truncated-high.gguf"
    with open(run / STAGED["high"], "rb") as f, open(bad, "wb") as g:
        g.write(f.read(32 << 20))
    r = switch(d, LOW, HIGH, path="models/truncated-high.gguf")
    bad.unlink()
    return r


def drain_refusal(d):
    began = int(time.time() * 1000)
    handle, _ = handle_of(d, "low")
    t, box = in_flight(d, *LOW)
    r = d.cli("models", "switch", "low", str(handle), STAGED["high"], "high", "--wait-ms", "1", timeout=300)
    t.join()
    fields = dict(line.split(": ", 1) for line in r["out"].splitlines() if ": " in line)
    return {"began_ms": began, "exit": r["exit"], "fields": fields, "err": r["err"].strip()[-400:], "in_flight": box,
            "low_after": infer(d, "low", "qwen2.5", m.FINGERPRINT, 48), "handle_after": handle_of(d, "low")}


def references(d, model, template):
    """Greedy outputs of the resident model, used to attribute later answers."""
    return {"short": infer(d, model, template, m.FINGERPRINT, 48)["output"],
            "long": infer(d, model, template, LONG_PROMPT, 200)["output"]}


def journey(d, run, trips):
    R = {"switches": [], "refs": {"low": references(d, *LOW)}}
    time.sleep(15)
    for trip in range(trips):
        R["switches"].append(switch(d, LOW, HIGH))
        if trip == 0:
            R["refs"]["high"] = references(d, *HIGH)
        time.sleep(20)
        R["switches"].append(switch(d, HIGH, LOW))
        time.sleep(20)
    R["drain_refusal"] = drain_refusal(d)
    R["failed_target"] = failed_target(d, run)
    time.sleep(10)
    R["unload"] = d.cli("models", "unload", "low", "--wait-ms", "30000")
    R["no_resident"] = {t: infer(d, t, tpl, m.FINGERPRINT, 16) for t, tpl in (LOW, HIGH)}
    return R


def main():
    exe, run, out, low, high = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], sys.argv[5]
    trips = int(sys.argv[6]) if len(sys.argv) > 6 else 3
    layers = gpu.gpu_layers()  # Refuse a bad value before anything is staged.
    out.mkdir(parents=True, exist_ok=True)
    digests = stage(run, low, high)
    d = Daemon(run, exe, daemon_env("sw", TOTAL, layers), "switch")
    d.start(STAGED["low"], "low", out)
    watch = Watch(d)
    vram = gpu.start_vram(d.proc.pid, watch.halt, layers)  # None on a CPU run
    result = {"exe": exe, "exe_sha256": sha256_file(exe), "models": digests, "limit_bytes": TOTAL,
              "n_gpu_layers": layers, "load_ms": d.wait_loaded("low")}
    watch.start()
    try:
        result.update(journey(d, run, trips))
    finally:
        watch.halt.set()
        result["vram"] = gpu.vram_receipt(vram)
        result["stop"] = d.stop()
    result["readiness"] = watch.events
    result["models_after"] = {t: sha256_file(run / p) for t, p in STAGED.items()}
    result["summary"] = summarise(out, result)
    (out / "cold-switch.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(json.dumps(result["summary"], indent=1))


if __name__ == "__main__":
    main()
