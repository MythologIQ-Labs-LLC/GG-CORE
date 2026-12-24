"""Native adaptive low->high->low DEV-RUN on Windows (#50, #137).

python adaptive_native.py EXE RUN_DIR OUT_DIR LOW_GGUF HIGH_GGUF

RUN_DIR becomes the daemon's base: models/ (hard links to the given GGUFs) and adaptive/
(pinned policy inputs). OUT_DIR must not exist. Phases: measure each tier, write the
pinned policy from those measurements, run the daemon with the policy (idle upshift,
pressure downshift, a tampered upshift target, unload to no resident), then summarise
Job Object peak memory and per-switch reclamation. A development run, not qualification."""
import hashlib
import inspect
import json
import os
import sys
import threading
import time
from pathlib import Path

import adaptive_native_measure as m
import d6_sampling as gpu
from adaptive_native_lib import Daemon, StatusPoller, daemon_env, infer, sha256_file, write_pinned
from adaptive_native_report import summarise_run

# The high tier's staged file name and chat template, e.g. "qwen2.5-1.5b-instruct-q4_k_m.gguf:qwen2.5".
HIGH_NAME, HIGH_TEMPLATE = os.environ.get(
    "GG_ADAPTIVE_HIGH", "smollm2-1.7b-instruct-q4_k_m.gguf:chatml").rsplit(":", 1)
TOTAL = 4 << 30
POLICY = {"dwell_ms": 0, "cooldown_ms": 45000, "window_ms": 600000, "max_switches_per_window": 10,
          "min_improvement_bps": 1000, "quality_floor_bps": 0, "require_custody": True,
          "pressure_queue_depth": 2, "idle_queue_depth": 0, "release_wait_ms": 120000, "evaluate_every_ms": 250}


def stage(run, low_src, high_src):
    (run / "models").mkdir(parents=True)
    (run / "adaptive").mkdir()
    tiers = []
    for tier_id, src, name, template in (("low", low_src, "qwen2.5-0.5b-instruct-q4_k_m.gguf", "qwen2.5"),
                                         ("high", high_src, HIGH_NAME, HIGH_TEMPLATE)):
        os.link(src, run / "models" / name)
        rel = f"models/{name}"
        tiers.append({"id": tier_id, "path": rel, "template": template,
                      "sha256": sha256_file(run / rel), "size_bytes": (run / rel).stat().st_size})
    return tiers


def workload(run):
    protocol = gpu.protocol(len(m.QUESTIONS), gpu.gpu_layers()).encode()
    def h(b):
        return hashlib.sha256(b).hexdigest()

    value = {"schema_version": 1, "task": "text_generation", "mode": "unary",
             "dataset_sha256": h(m.dataset_bytes()), "rubric_sha256": h(inspect.getsource(m.score).encode()),
             "harness_sha256": sha256_file(m.__file__), "preprocessing_sha256": h(b"chat template per tier"),
             "execution_protocol_sha256": h(protocol), "max_input_bytes": 4096, "max_input_tokens": 1024,
             "concurrency": 1, "batch_size": 1, "context_tokens": 4096, "timeout_ms": 30000,
             "generation": {"max_tokens": 16, "temperature": 0.0, "top_p": 1.0, "top_k": 40}}
    return write_pinned(run / "adaptive" / "workload.json", value)


def record(tier, receipt, set_sha, workload_sha):
    working = max((receipt["private_bytes_peak"] or 0) - (receipt["private_bytes_after_load"] or 0), 64 << 20)
    return {"key": {"artifact_set_sha256": set_sha, "runtime_sha256": receipt["runtime_sha256"],
                    "environment_sha256": receipt["environment_sha256"], "workload_sha256": workload_sha,
                    "backend": "gguf", "task": "text_generation", "target": "cpu"},
            "receipt_sha256": receipt["receipt_sha256"], "quality_bps": receipt["quality_bps"],
            "p95_inference_ms": receipt["p95_inference_ms"], "p95_cold_load_ms": receipt["cold_load_ms"],
            "resident_memory_bytes": tier["size_bytes"], "working_memory_bytes": working,
            "streaming_supported": True}


def write_policy(run, tiers, receipts):
    workload_sha = workload(run)
    entries, records = [], []
    for tier in tiers:
        manifest = {"schema_version": 1, "assets": [{"role": "weights", "path": tier["path"],
                                                      "size_bytes": tier["size_bytes"], "sha256": tier["sha256"]}]}
        set_path = f"adaptive/{tier['id']}.set.json"
        set_sha = write_pinned(run / set_path, manifest)
        entries.append({"id": tier["id"], "path": tier["path"], "sha256": tier["sha256"],
                        "artifact_manifest": {"path": set_path, "sha256": set_sha}})
        records.append(record(tier, receipts[tier["id"]], set_sha, workload_sha))
    catalog_sha = write_pinned(run / "adaptive" / "catalog.json", {"schema_version": 1, "records": records})
    policy = dict(POLICY, schema_version=1, enabled=True, task="text_generation", tiers=entries,
                  evidence_catalog={"path": "adaptive/catalog.json", "sha256": catalog_sha},
                  workload={"path": "adaptive/workload.json", "sha256": workload_sha})
    write_pinned(run / "adaptive" / "policy.json", policy)
    return "adaptive/policy.json"


def flood(d, poller, tiers, prints, seconds, log):
    templates = {t["id"]: t["template"] for t in tiers}
    end = time.monotonic() + seconds

    def client():
        while time.monotonic() < end:
            tier = (poller.latest() or {}).get("current_tier") or "high"
            r = infer(d, tier, templates[tier], m.FINGERPRINT, 48)
            log.append({"t_ms": int(time.time() * 1000), "tier": tier, "ok": r["ok"], "ms": r["ms"],
                        "served_by_requested": r["ok"] and r["output"] == prints[tier],
                        "error": r["error"], "tokens": r["tokens"], "daemon_cpu_ms": r["daemon_cpu_ms"]})
    workers = [threading.Thread(target=client) for _ in range(4)]
    for w in workers:
        w.start()
    for w in workers:
        w.join()


def adaptive_run(exe, run, out, tiers, receipts, policy_path):
    layers = gpu.gpu_layers()
    env = dict(daemon_env("run", TOTAL, layers), GG_CORE_ADAPTIVE_POLICY=policy_path)
    d = Daemon(run, exe, env, "adaptive")
    d.start(tiers[0]["path"], "low", out)
    poller = StatusPoller(d)
    # Sampled from process start: the idle upshift can come before a sampler started after
    # the load has its first reading, which leaves that switch without a "before" sample.
    vram = gpu.start_vram(d.proc.pid, poller.halt, layers)
    R = {"load_ms": d.wait_loaded("low")}
    R["identity"] = d.json("models", "select", "--task", "text_generation")
    poller.start()
    prints = {t["id"]: receipts[t["id"]]["fingerprint"] for t in tiers}
    up = poller.wait_for(lambda s: s.get("current_tier") == "high", 120)
    R["upshift"] = up
    if not up:
        R["held"] = poller.events[-1] if poller.events else None
    R["high_answers"] = infer(d, "high", HIGH_TEMPLATE, m.FINGERPRINT, 48)
    time.sleep(40)
    poller.wait_for(lambda s: s.get("cooldown_remaining_ms", 0) == 0, 30)
    R["requests"] = []
    flood(d, poller, tiers, prints, 25, R["requests"])
    R["downshift"] = poller.wait_for(lambda s: s.get("current_tier") == "low", 120)
    R["low_answers"] = infer(d, "low", "qwen2.5", m.FINGERPRINT, 48)
    time.sleep(30)
    R["tamper"] = tampered_upshift(d, poller, run, tiers[1], Path(out) / "daemon-adaptive.log")
    time.sleep(5)  # Separate rollback sampling from the unload request.
    R["no_resident"] = no_resident(d, poller)
    poller.halt.set()
    R["vram"] = gpu.vram_receipt(vram)
    R["stop"] = d.stop()
    R["status_events"] = poller.events
    return R


def rollback_diagnostic(log, offset, status, expected, actual):
    last = (status or {}).get("last_switch") or {}
    if last.get("outcome") != "rolled_back_unverified" or last.get("to_tier") != "high":
        return "unknown"
    try:
        with log.open("rb") as stream:
            stream.seek(offset)
            chunk = stream.read(1048577)
    except OSError:
        return "unknown"
    marker = f"manifest declares sha256 {expected} but the file hashes to {actual}".encode()
    if len(chunk) <= 1048576 and expected != actual and marker in chunk:
        return "model hash mismatch (daemon log)"
    return "unknown"


def rollback_in_window(baseline, events, start, end):
    """Only accept one distinct, fresh rollback after the observed downshift."""
    prior = (baseline or {}).get("last_switch") or {}
    at = prior.get("at_unix_ms")
    if (type(at) is not int or not 0 < at < start < end or baseline.get("enabled") is not True
            or baseline.get("current_tier") != "low" or prior.get("to_tier") != "low"
            or prior.get("outcome") != "loaded_unverified"):
        return None
    candidate = None
    for event in events:
        status = event.get("status") or {}
        last = status.get("last_switch") or {}
        stamp = last.get("at_unix_ms")
        if status.get("enabled") is not True or status.get("current_tier") != "low":
            return None
        if last == prior and candidate is None:
            continue
        if (type(stamp) is not int or not start < stamp <= event["t_ms"] <= end
                or last.get("to_tier") != "high" or last.get("outcome") != "rolled_back_unverified"
                or (candidate and last != candidate["last_switch"])
                or (candidate and status.get("last_switch_cause") != candidate.get("last_switch_cause"))):
            return None
        candidate = status
    return candidate


def tampered_upshift(d, poller, run, high, log):
    target, held = run / high["path"], run / (high["path"] + ".held")
    before = len(poller.events)
    baseline = poller.events[before - 1]["status"] if before else None
    offset = log.stat().st_size
    os.replace(target, held)
    try:
        with open(held, "rb") as src, open(target, "xb") as dst:
            dst.write(src.read(32 << 20))
        start = time.time_ns() // 1000000
        actual = sha256_file(target)
        prior = (baseline or {}).get("last_switch")
        changed = poller.wait_for(lambda s: s.get("last_switch") != prior, 120)
        events = poller.events[before:]
        end = time.time_ns() // 1000000
        seen = rollback_in_window(baseline, events, start, end) if changed else None
        out = {"status": seen, "low_answers_after": infer(d, "low", "qwen2.5", m.FINGERPRINT, 48),
               "baseline_switch": prior, "target_ready_ms": start, "observation_end_ms": end}
        # Authoritative cause: the daemon's closed code, read with the same accepted
        # rollback (one status snapshot). The log diagnostic stays advisory only.
        out["cause_code"] = (seen or {}).get("last_switch_cause")
        out["cause_diagnostic"] = rollback_diagnostic(log, offset, seen, high["sha256"], actual)
    finally:
        os.replace(held, target)
    out["restored_sha_ok"] = sha256_file(target) == high["sha256"]
    return out


def no_resident(d, poller):
    start = time.time_ns() // 1000000
    unload = d.cli("models", "unload", "low")
    end = time.time_ns() // 1000000
    time.sleep(31 if unload["exit"] == 0 else 3)
    return {"requested_ms": start, "completed_ms": end, "unload": unload, "status": poller.latest(), "list": d.json("models", "list"),
            "infer_low": infer(d, "low", "qwen2.5", m.FINGERPRINT, 8),
            "infer_high": infer(d, "high", HIGH_TEMPLATE, m.FINGERPRINT, 8)}


def main():
    exe, run, out, low, high = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], sys.argv[5]
    layers = gpu.gpu_layers()  # Refuse a bad value before anything is staged.
    out.mkdir(parents=True, exist_ok=False)
    tiers = stage(run, low, high)
    receipts = {t["id"]: m.measure(exe, run, out, t, TOTAL) for t in tiers}
    policy_path = write_policy(run, tiers, receipts)
    result = {"exe": exe, "exe_sha256": sha256_file(exe), "tiers": tiers, "n_gpu_layers": layers,
              "dataset": os.environ.get("GG_ADAPTIVE_DATASET", "facts24"),
              "measurements": {k: {x: v.get(x) for x in v if x != "results"} for k, v in receipts.items()}}
    result["run"] = adaptive_run(exe, run, out, tiers, receipts, policy_path)
    # The raw run is written first so a summary failure cannot lose the native observations.
    (out / "adaptive-native.raw.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    result["summary"] = summarise_run(out, result)
    (out / "adaptive-native.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(json.dumps(result["summary"], indent=1))


if __name__ == "__main__":
    main()
