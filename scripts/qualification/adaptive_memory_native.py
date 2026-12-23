"""Native proof of memory-aware adaptive switching (OD-18) on Windows. DEV-RUN.

python adaptive_memory_native.py EXE RUN_DIR OUT_DIR LOW_GGUF HIGH_GGUF

Environment as adaptive_native.py (GG_ADAPTIVE_HIGH, GG_ADAPTIVE_GPU_LAYERS, GG_ADAPTIVE_DATASET), plus
GG_MEMORY_VRAM_LOW_MIB / GG_MEMORY_VRAM_HIGH_MIB: per-process VRAM measured for each tier at that layer
count (defaults 925 / 1527, the 99-layer qwen2.5 0.5b / 1.5b figures).

Measures both tiers once, then runs one daemon per scenario with its own pinned policy:
  fits        margins that fit: the step up comes only after the room hold, trigger queue_idle
  vram_short  a VRAM margin no device can meet: no step up, hold device_memory (GPU runs only)
  host_low    a test-owned process commits and touches 14 GiB of RAM until the host is below the low mark:
              step down with trigger host_memory_low, then no step up while backoff lasts,
              and the host reading recovers once that process has gone
Nothing here acts on any process the script did not start. A development run, not qualification."""
import ctypes
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import adaptive_native as an
import adaptive_native_measure as m
import d6_sampling as gpu
from adaptive_native_lib import Daemon, StatusPoller, daemon_env, infer, write_pinned

GIB = 1 << 30
HOLD_MS = 5000
HOST = {"fits": lambda free: (1 * GIB, GIB // 2), "host_low": lambda free: (free - 10 * GIB, free - 12 * GIB)}
HOG = ("import sys\nbufs = []\nfor _ in range(int(sys.argv[1])):\n    b = bytearray(1 << 30)\n"
       "    b[::4096] = b'\\x01' * len(b[::4096])\n    bufs.append(b)\n"
       "print('ready', flush=True)\nsys.stdin.read()\n")


class MemoryStatus(ctypes.Structure):
    _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [
        (name, ctypes.c_ulonglong) for name in ("total", "avail", "page_total", "page_avail", "virt_total",
                                                "virt_avail", "ext")]


def host_available():
    status = MemoryStatus()
    status.length = ctypes.sizeof(status)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
        raise OSError("GlobalMemoryStatusEx failed")
    return status.avail


def vram_mib(tier_id):
    return int(os.environ.get(f"GG_MEMORY_VRAM_{tier_id.upper()}_MIB", {"low": 925, "high": 1527}[tier_id]))


def scenario_policy(run, name, layers, free):
    """The measured base policy plus this scenario's memory blocks, pinned under its own name."""
    policy = json.loads((run / "adaptive" / "policy.json").read_text(encoding="utf-8"))
    if name in HOST:
        margin, low = HOST[name](free)
        policy["host_memory"] = {"margin_bytes": margin, "low_bytes": low, "low_hold_ms": HOLD_MS,
                                 "room_hold_ms": HOLD_MS}
    if layers:
        short = name == "vram_short"
        policy["vram"] = {"margin_bytes": (1 << 40) if short else 256 << 20, "measured_gpu_layers": layers,
                          "room_hold_ms": HOLD_MS}
        for tier in policy["tiers"]:
            tier["vram_bytes"] = vram_mib(tier["id"]) << 20
    path = f"adaptive/policy-{name}.json"
    write_pinned(run / path, policy)
    return path, policy


class Session:
    """One daemon on one scenario policy, with status and VRAM polling."""

    def __init__(self, exe, run, out, name, layers, policy_path, low_path):
        env = dict(daemon_env(name.replace("_", ""), an.TOTAL, layers), GG_CORE_ADAPTIVE_POLICY=policy_path)
        self.d, self.name = Daemon(run, exe, env, name), name
        self.d.start(low_path, "low", out)
        self.poller = StatusPoller(self.d)
        self.vram = gpu.start_vram(self.d.proc.pid, self.poller.halt, layers)
        self.load_ms = self.d.wait_loaded("low")
        self.began_ms = int(time.time() * 1000)
        self.poller.start()

    def tier(self):
        return (self.poller.latest() or {}).get("current_tier")

    def saw(self, decision):
        return any((e["status"] or {}).get("last_decision") == decision for e in self.poller.events)

    def first(self, decision):
        return next((e["t_ms"] for e in self.poller.events
                     if (e["status"] or {}).get("last_decision") == decision), None)

    def stays(self, tier, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if self.tier() != tier:
                return False
            time.sleep(0.25)
        return True

    def close(self):
        self.poller.halt.set()
        return {"load_ms": self.load_ms, "vram": gpu.vram_receipt(self.vram), "stop": self.d.stop(),
                "status_events": self.poller.events}


def fits(s, layers):
    up = s.poller.wait_for(lambda st: st.get("current_tier") == "high", 120)
    at = ((up or {}).get("last_switch") or {}).get("at_unix_ms", 0)
    settling = s.first("memory_settling")
    checks = {"stepped_up": bool(up), "trigger_queue_idle": (up or {}).get("last_switch_trigger") == "queue_idle",
              "settled_for_room_hold": settling is not None and at - settling >= HOLD_MS,
              "host_reading_reported": type((up or {}).get("host_available_bytes")) is int,
              "high_serves": infer(s.d, "high", an.HIGH_TEMPLATE, m.FINGERPRINT, 16)["ok"]}
    if layers:
        checks["device_reading_reported"] = any(
            type((e["status"] or {}).get("device_free_bytes")) is int for e in s.poller.events)
    return {"checks": checks, "upshift": up}


def vram_short(s, layers):
    first = s.poller.wait_for(lambda st: st.get("current_tier") == "low", 10)  # the poller has only just started
    held = bool(first) and s.stays("low", 30)
    return {"checks": {"no_step_up": held, "hold_device_memory": s.saw("device_memory"),
                       "low_serves": infer(s.d, "low", "qwen2.5", m.FINGERPRINT, 16)["ok"]}}


def hog(gib):
    proc = subprocess.Popen([sys.executable, "-c", HOG, str(gib)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    return proc if proc.stdout.readline().strip() == b"ready" else None


def host_low(s, layers, policy):
    low = policy["host_memory"]["low_bytes"]
    up = s.poller.wait_for(lambda st: st.get("current_tier") == "high", 120)
    before, proc = host_available(), hog(14) if up else None
    result = {"upshift": up, "available_before_hog": before, "low_bytes": low}
    if proc is None:
        return dict(result, checks={"stepped_up": bool(up), "hog_started": False})
    try:
        result["available_with_hog"] = host_available()
        down = s.poller.wait_for(lambda st: st.get("current_tier") == "low", 150)
    finally:
        proc.stdin.close()
        proc.wait(timeout=120)
    time.sleep(5)
    result.update(downshift=down, available_after_hog=host_available())
    backoff = s.poller.wait_for(lambda st: st.get("last_decision") == "memory_backoff", 90)
    result["checks"] = {
        "stepped_up": True, "hog_started": True, "host_went_below_low": result["available_with_hog"] < low,
        "stepped_down": bool(down),
        "trigger_host_memory_low": (down or {}).get("last_switch_trigger") == "host_memory_low",
        "host_recovered": result["available_after_hog"] > low,
        "backoff_reported_after_recovery": bool(backoff), "no_step_up_during_backoff": s.stays("low", 20),
        "low_serves": infer(s.d, "low", "qwen2.5", m.FINGERPRINT, 16)["ok"]}
    return result


STEPS = {"fits": lambda s, layers, policy: fits(s, layers),
         "vram_short": lambda s, layers, policy: vram_short(s, layers),
         "host_low": host_low}


def run_scenario(exe, run, out, name, layers, low_path):
    if name == "vram_short" and not layers:
        return {"result": "NOT RUN", "reason": "n_gpu_layers=0"}
    free = host_available()
    if name == "host_low" and free < 24 * GIB:
        return {"result": "NOT RUN", "reason": f"only {free >> 30} GiB available; needs 24"}
    path, policy = scenario_policy(run, name, layers, free)
    session = Session(exe, run, out, name, layers, path, low_path)
    try:
        result = STEPS[name](session, layers, policy)
    finally:
        closing = session.close()
    result.update(policy=path, host_available_at_start=free, graceful_stop=closing["stop"]["exit"] == 0,
                  load_ms=closing["load_ms"])
    result["result"] = "PASS" if all(result["checks"].values()) and result["graceful_stop"] else "FAIL"
    (out / f"memory-{name}.raw.json").write_text(json.dumps(dict(result, **closing), indent=1), encoding="utf-8")
    return result


def main():
    exe, run, out, low, high = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], sys.argv[5]
    layers = gpu.gpu_layers()
    out.mkdir(parents=True, exist_ok=False)
    tiers = an.stage(run, low, high)
    receipts = {t["id"]: m.measure(exe, run, out, t, an.TOTAL) for t in tiers}
    if any(r.get("private_bytes_after_load") is None for r in receipts.values()):
        raise SystemExit("measurement failed: no memory sample after a tier loaded")
    an.write_policy(run, tiers, receipts)
    report = {"exe": exe, "exe_sha256": an.sha256_file(exe), "n_gpu_layers": layers, "tiers": tiers,
              "classification": "DEV-RUN", "scenarios": {}}
    for name in ("fits", "vram_short", "host_low"):
        report["scenarios"][name] = run_scenario(exe, run, out, name, layers, tiers[0]["path"])
        time.sleep(5)
    ran = [s["result"] for s in report["scenarios"].values() if s["result"] != "NOT RUN"]
    report["verdict"] = "PASS" if ran and all(r == "PASS" for r in ran) and len(ran) == 3 else (
        "REVIEW" if ran and all(r == "PASS" for r in ran) else "FAIL")
    (out / "adaptive-memory-native.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(json.dumps({k: (v if k != "scenarios" else {n: dict(result=s["result"], checks=s.get("checks"),
                                                               reason=s.get("reason")) for n, s in v.items()})
                      for k, v in report.items() if k != "tiers"}, indent=1))


if __name__ == "__main__":
    main()
