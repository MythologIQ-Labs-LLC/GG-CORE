"""Single-GPU Windows development soak. Use a verified package on an idle machine."""
import argparse
import hashlib
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path
from statistics import median

import journey_cli as cli
from qwen4_functional import client_env, daemon_env
from qwen4_gpu import DeviceMemory
from qwen4_endurance_requests import failure_class, timed_ask  # noqa: F401
from qwen4_steps import RECLAIM_SLACK_MIB, Run, require_text

FIRST = "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"
MODEL = "models/qwen4/" + FIRST
MANIFEST = Path(__file__).resolve().parents[2] / "packaging/qwen4-dev/qwen4.manifest.json"
SLACK = RECLAIM_SLACK_MIB


def check(ok, code):
    if not ok:
        raise cli.JourneyError(code)


def inspect_package(root, manifest=None):
    binary = root / "bin"
    model = binary / MODEL
    manifest = manifest or MANIFEST
    expected = json.loads(manifest.read_text(encoding="utf-8-sig"))
    issues = []
    for name in ("gg-core-cli.exe", "cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"):
        path = binary / name
        if not path.is_file() or not path.stat().st_size:
            issues.append("missing-or-empty:" + name)
    installed = Path(str(model) + ".manifest.json")
    if not installed.is_file() or installed.stat().st_size > 65536:
        issues.append("missing-or-oversize-manifest")
    else:
        try:
            if json.loads(installed.read_text(encoding="utf-8-sig")) != expected:
                issues.append("manifest-differs-from-checkout")
        except ValueError:
            issues.append("invalid-manifest")
    for name, spec in [(FIRST, expected), (expected["shards"][0]["file"], expected["shards"][0])]:
        path = model.parent / name
        size = path.stat().st_size if path.is_file() else 0
        if size != spec["size_bytes"]:
            issues.append(f'{name}:expected={spec["size_bytes"]},actual={size}')
    return issues


def trend(values):
    # Compare like-for-like checkpoints; skip first cycle for the sustained signal.
    warm = values[1:]
    width = min(3, len(warm) // 2)
    sustained = width >= 2 and min(warm[-width:]) > max(warm[:width])
    return {"higher_final_window": sustained, "window_samples": width if width >= 2 else 0,
            "delta_mib": values[-1] - values[0], "peak_mib": max(values),
            "strict_growth_after_warmup": len(warm) >= 3 and all(
                b > a for a, b in zip(warm, warm[1:]))}


def window(run, label):
    run.gpu.window(label)
    values = run.gpu.report["samples"][label]
    check(len(values) == 3 and None not in values, "single-gpu-samples-required")
    return values


def checkpoint(run, label):
    run.sample(label)
    point = run.r["memory"][label]
    rss = point.get("daemon_working_set_mib")
    check(type(rss) is int and rss > 0, "daemon-rss-unavailable")
    private = point.get("daemon_private_mib")
    check(type(private) is int and private > 0, "daemon-private-bytes-unavailable")
    values = window(run, label + "_window")
    # Working set includes trimmed and re-faulted mapped pages; private bytes is the
    # committed heap, so a leak shows there while page-cache noise does not.
    return {"rss_mib": rss, "private_mib": private, "gpu_mib": median(values)}


def journal(stream, report, row=None):
    """Append one recoverable observation. Only the final receipt carries a verdict."""
    event = {"classification": "DEV-RUN-INCOMPLETE", "stage": report["stage"],
             "cli_sha256": report["cli_sha256"], "planned_cycles": report["planned_cycles"]}
    if row is not None:
        event["cycle"] = row
    stream.write(json.dumps(event, allow_nan=False) + "\n")
    stream.flush()
    os.fsync(stream.fileno())


def unload_with_evidence(run, row):
    # No stale readings if an unload fails before collecting new measurements.
    keys = ("unload_exit", "daemon_gpu_mib", "gpu_held_after_unload_mib")
    for key in keys:
        run.r.pop(key, None)
    try:
        run.unload()
    finally:
        row["unload_evidence"] = {key: run.r[key] for key in keys if key in run.r}


def exercise(run, cycles, requests, report, progress=None):
    run.gpu = DeviceMemory(run.r)
    report["stage"] = "baseline"
    report["gpu"] = run.gpu.report
    if progress is not None:
        journal(progress, report)
    base = window(run, "before")
    check(max(base) - min(base) <= SLACK, "unstable-baseline")
    run.r["memory"]["before_serve"] = {"gpu_used_mib": min(base)}
    rows = report["cycles"] = []
    try:
        for i in range(cycles):
            row = {"cycle": i + 1}
            rows.append(row)
            report["stage"] = "load"
            start = time.monotonic()
            if i == 0:
                run.serve()
            else:
                load = cli.invoke(run.binary, run.env, ["models", "load", run.path, "--id", run.id],
                                  timeout=1800)
                check(load.returncode == 0, "reload-failed")
                cli.wait_ready(run.binary, run.env, run.daemon, [run.id], 1800)
            row["load_seconds"] = round(time.monotonic() - start, 3)
            report["stage"] = "generate"
            row["requests_completed"] = 0
            for j in range(requests):
                reply = timed_ask(run, row, j)
                check(reply.get("finish_reason") in ("length", "stop"), "incomplete-answer")
                row["requests_completed"] += 1
                row.setdefault("request_seconds", []).append(reply.get("seconds"))
            report["stage"] = "loaded-status"
            run.status()
            row["loaded"] = checkpoint(run, f"loaded_{i}")
            report["stage"] = "unload"
            unload_with_evidence(run, row)
            row["unloaded"] = checkpoint(run, f"unloaded_{i}")
            # Match the integrated Windows journey's process attribution.
            observed = run.r["daemon_gpu_mib"]
            before, after = observed["loaded"], observed["after_unload"]
            attributed = before is not None and before > SLACK and after is not None
            row["gpu_source"] = "daemon" if attributed else "device"
            if attributed:
                check(0 <= after <= SLACK, "daemon-gpu-not-reclaimed")
                for phase, value in (("loaded", before), ("unloaded", after)):
                    row[phase]["gpu_mib"] = value
            else:
                points = run.gpu.report["samples"]
                check(min(points[f"loaded_{i}_window"]) > max(base) + SLACK, "gpu-residency-unconfirmed")
                check(max(points[f"unloaded_{i}_window"]) <= min(base) + SLACK, "gpu-not-reclaimed")
            check(row["gpu_source"] == rows[0]["gpu_source"], "gpu-attribution-changed")
            report["trends"] = {phase + "_" + field: trend([r[phase][field] for r in rows])
                                for phase in ("loaded", "unloaded")
                                for field in ("rss_mib", "private_mib", "gpu_mib")}
            if progress is not None:
                report["stage"] = "cycle-complete"
                journal(progress, report, row)
        report["stage"] = "shutdown"
    finally:
        try:
            run.stop()
        finally:
            report["shutdowns"] = run.r.get("shutdowns", [])
            report["gpu"] = run.gpu.report
    stops = report["shutdowns"]
    check(len(stops) == 1 and not stops[0]["forced_kill"] and stops[0]["exit"] == 0, "unclean-stop")
    time.sleep(5)
    final = window(run, "final")
    reasons = report["review_reasons"] = [
        name for name, t in report["trends"].items()
        if t["higher_final_window"] or t["strict_growth_after_warmup"]]
    if max(abs(v - min(base)) for v in final) > SLACK:
        report["device_drift_after_stop"] = True
        if rows[0]["gpu_source"] == "device":
            raise cli.JourneyError("gpu-held-after-stop")
        reasons.append("device_drift_after_stop")
    report["stage"] = "complete"
    return "REVIEW" if reasons else "PASS"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--requests", type=int, default=5)
    parser.add_argument("--run", action="store_true", help="launch the previously verified package")
    args = parser.parse_args()
    if args.cycles < 4 or args.requests < 1:
        parser.error("need at least four cycles and one request per cycle")
    root = args.package.resolve()
    if args.receipt.resolve().is_relative_to(root):
        parser.error("write the receipt outside the package")
    report = dict(classification="DEV-RUN", stage="package", verdict="FAIL",
                  planned_cycles=args.cycles, requests_per_cycle=args.requests)
    with args.receipt.open("x", encoding="utf-8") as output:
        try:
            report["issues"] = inspect_package(root)
            check(not report["issues"], "package-incomplete")
            binary = root / "bin/gg-core-cli.exe"
            with binary.open("rb") as stream:
                report["cli_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
            if args.run:
                args.n_ctx, args.max_total_memory = 8192, 48 << 30
                with tempfile.TemporaryDirectory(prefix="gg-soak-") as temp:
                    # Kept beside the receipt so a failed cycle can be diagnosed afterwards.
                    log = args.receipt.with_name(args.receipt.name + ".daemon.log")
                    log.touch(exist_ok=False)
                    run = Run(binary, MODEL, "qwen4", daemon_env(args), dict(client_env(temp), GGQ_TEMP=temp), log)
                    progress_path = args.receipt.with_name(args.receipt.name + ".progress.jsonl")
                    with progress_path.open("x", encoding="utf-8") as progress:
                        report["verdict"] = exercise(run, args.cycles, args.requests, report, progress)
            else:
                report["verdict"] = "LAYOUT-ONLY"
        except (cli.JourneyError, OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as exc:
            report["verdict"] = "FAIL"
            report["error"] = type(exc).__name__
            if isinstance(exc, cli.JourneyError):
                report["error"] = str(exc).split(":", 1)[0][:80]
        finally:
            json.dump(report, output, indent=2, allow_nan=False)
    print(report["verdict"], report["stage"], report.get("error", ""), *report.get("issues", []))
    return int(report["verdict"] not in ("PASS", "LAYOUT-ONLY"))


if __name__ == "__main__":
    raise SystemExit(main())
