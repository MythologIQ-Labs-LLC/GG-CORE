#!/usr/bin/env python3
"""Integrated standalone operator journey through the packaged CLI (#161, C2).

serve, infer/stream, concurrency, client-abort reclaim, auth/path refusals, typed ONNX,
A->B->A switch, hard kill + restart, persisted status, reused-operation refusal. Offline,
hash-pinned inputs; redacted receipt (codes only). Missing optional fixture = NOT_RUN.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

import journey_cli as cli
from journey_cli import JourneyError

SEQUENCE = ("identity", "ready", "probes", "infer", "stream", "concurrency", "abort_reclaim",
            "auth_refusals", "path_refusals", "typed_onnx", "switch_forward", "switch_back",
            "restart_status", "reused_operation")


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for chunk in iter(lambda: data.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def pinned(stage, rel, digest):
    path = (stage / rel).resolve(strict=True)
    if not path.is_relative_to(stage.resolve()) or not path.is_file():
        raise JourneyError("input-outside-stage")
    if sha256_file(path) != digest:
        raise JourneyError("input-sha-mismatch")
    return path


def verify_spec(spec, stage):
    binary = pinned(stage, spec["binary"], spec["binary_sha256"])
    for key in ("model_a", "model_b"):
        pinned(stage, spec[key]["path"], spec[key]["sha256"])
    onnx = spec.get("onnx_embedding")
    if onnx:
        for k in ("path", "manifest"):
            pinned(stage, onnx[k], onnx[k + "_sha256"])
    return binary


class Journey:
    def __init__(self, binary, spec, stage, env):
        self.binary, self.spec, self.stage, self.env = binary, spec, stage, env
        self.results, self.daemon, self.ops, self.daemon_log = {}, None, {}, None
        self.a, self.b = spec["model_a"], spec["model_b"]

    def run(self, name, fn):
        try:
            outcome = fn()
            self.results[name] = outcome if isinstance(outcome, str) else "PASS"
        except JourneyError as exc:
            self.results[name] = "FAIL:" + str(exc)
        except (ValueError, KeyError, IndexError) as exc:
            self.results[name] = "FAIL:malformed-" + type(exc).__name__
        except (OSError, subprocess.SubprocessError) as exc:
            self.results[name] = "FAIL:os-" + type(exc).__name__

    def serve(self):
        args = [str(self.binary), "serve", "--model", self.a["path"], "--model-id", self.a["id"]]
        extra = {k: str(v) for k, v in self.spec.get("daemon_env", {}).items()
                 if k.startswith("GG_CORE_") and k != "GG_CORE_SOCKET_PATH"}
        log = open(self.daemon_log, "ab") if self.daemon_log else subprocess.DEVNULL
        self.daemon = subprocess.Popen(args, cwd=str(self.stage), env=dict(self.env, **extra),
                                       stdout=log, stderr=log)
        cli.wait_ready(self.binary, self.env, self.daemon, [self.a["id"]], 300)

    def identity(self):
        out = cli.invoke(self.binary, self.env, ["version", "--json"], timeout=15)
        report = json.loads(out.stdout) if out.returncode == 0 else {}
        if report.get("commit") != self.spec["source_commit"]:
            raise JourneyError("producer-commit-mismatch")

    def probes(self):
        for probe in ("health", "live", "ready"):
            if cli.invoke(self.binary, self.env, [probe], timeout=30).returncode != 0:
                raise JourneyError("probe-" + probe)

    def concurrency(self):
        with ThreadPoolExecutor(3) as pool:
            runs = list(pool.map(lambda _: cli.infer(self.binary, self.env, self.a["id"]), range(3)))
        if any(rc != 0 or size == 0 for rc, size in runs):
            raise JourneyError("concurrent-infer-failed")

    def abort_reclaim(self):
        # Abort as many streams as the daemon admits at once; a leaked slot
        # would leave the following request queued until its timeout.
        for _ in range(int(self.spec.get("max_concurrent", 2))):
            cli.abort_stream(self.binary, self.env, self.a["id"])
        cli.require_infer(self.binary, self.env, self.a["id"], "infer-after-abort", timeout=120)

    def auth_refusals(self):
        load = ["models", "load", self.b["path"], "--id", "intruder"]
        wrong = dict(self.env, CORE_AUTH_TOKEN=secrets.token_hex(32))
        missing = {k: v for k, v in self.env.items() if k != "CORE_AUTH_TOKEN"}
        for env, code in ((wrong, "wrong-token"), (missing, "missing-token")):
            if not cli.refused(cli.invoke(self.binary, env, load, timeout=60)):
                raise JourneyError(code + "-not-refused")
        if "intruder" in cli.list_models(self.binary, self.env):
            raise JourneyError("unauthenticated-load-registered")

    def path_refusals(self):
        before = cli.list_models(self.binary, self.env)
        for rel, code in (("../outside.gguf", "traversal"), ("models", "directory")):
            res = cli.invoke(self.binary, self.env, ["models", "load", rel, "--id", "bad"], timeout=60)
            if not cli.refused(res):
                raise JourneyError(code + "-not-refused")
        if cli.list_models(self.binary, self.env) != before:
            raise JourneyError("refused-load-changed-registry")

    def typed_onnx(self):
        onnx = self.spec.get("onnx_embedding")
        if not onnx:
            return "NOT_RUN:no-onnx-fixture"
        args = ["models", "load", onnx["path"], "--id", onnx["id"]]
        if cli.invoke(self.binary, self.env, args, timeout=300).returncode != 0:
            raise JourneyError("onnx-load-refused")
        out = cli.invoke(self.binary, self.env, ["embed", "--model", onnx["id"], "--text", "x"])
        reply = json.loads(out.stdout) if out.returncode == 0 else {}
        if reply.get("dimensions") != onnx["dimensions"] or len(reply.get("vector", [])) != onnx["dimensions"]:
            raise JourneyError("embedding-shape")
        if cli.invoke(self.binary, self.env, ["models", "unload", onnx["id"]], timeout=120).returncode:
            raise JourneyError("onnx-unload-refused")

    def switch(self, src, dst, key):
        handle = cli.list_models(self.binary, self.env)[src["id"]][0]
        op = self.ops[key] = secrets.token_hex(32)
        args = ["models", "switch", src["id"], str(handle), dst["path"], dst["id"],
                "--wait-ms", "60000", "--operation-id", op]
        if cli.invoke(self.binary, self.env, args, timeout=600).returncode != 0:
            raise JourneyError("switch-not-loaded")
        cli.wait_ready(self.binary, self.env, self.daemon, [dst["id"]], 120)
        cli.require_infer(self.binary, self.env, dst["id"], "target-does-not-serve")
        if cli.infer(self.binary, self.env, src["id"])[0] == 0:
            raise JourneyError("source-still-served")

    def restart_status(self):
        self.daemon.kill()  # hard stop: persisted status must not need a clean exit
        self.daemon.wait(timeout=60)
        self.serve()
        for key in ("forward", "back"):
            args = ["models", "switch-status", self.ops[key]]
            if cli.invoke(self.binary, self.env, args, timeout=60).returncode != 0:
                raise JourneyError("persisted-status-" + key)

    def reused_operation(self):
        handle = cli.list_models(self.binary, self.env)[self.a["id"]][0]
        args = ["models", "switch", self.a["id"], str(handle), self.b["path"], "other",
                "--wait-ms", "1000", "--operation-id", self.ops["forward"]]
        if cli.invoke(self.binary, self.env, args, timeout=120).returncode != 1:
            raise JourneyError("reused-operation-not-refused")
        cli.require_infer(self.binary, self.env, self.a["id"], "source-lost-after-refusal")

    def run_all(self):
        steps = {
            "identity": self.identity, "ready": self.serve, "probes": self.probes,
            "infer": lambda: cli.require_infer(self.binary, self.env, self.a["id"], "infer-failed"),
            "stream": lambda: cli.require_infer(self.binary, self.env, self.a["id"], "stream-failed",
                                                stream=True),
            "concurrency": self.concurrency, "abort_reclaim": self.abort_reclaim,
            "auth_refusals": self.auth_refusals, "path_refusals": self.path_refusals,
            "typed_onnx": self.typed_onnx,
            "switch_forward": lambda: self.switch(self.a, self.b, "forward"),
            "switch_back": lambda: self.switch(self.b, self.a, "back"),
            "restart_status": self.restart_status, "reused_operation": self.reused_operation,
        }
        needs = {"switch_back": "switch_forward", "restart_status": "switch_back",
                 "reused_operation": "restart_status"}
        for name in SEQUENCE:
            blocked = needs.get(name)
            if name != "identity" and self.results.get("ready", "PASS") != "PASS":
                self.results[name] = "NOT_RUN:daemon-not-ready"
            elif blocked and self.results.get(blocked) != "PASS":
                self.results[name] = "NOT_RUN:needs-" + blocked
            else:
                self.run(name, steps[name])
        return self.results

    def stop(self):
        if self.daemon and self.daemon.poll() is None:
            self.daemon.terminate()
            try:
                self.daemon.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.daemon.kill()
                self.daemon.wait(timeout=30)


PIPE_PREFIX = "\\\\.\\pipe\\ggjourney-"  # \\.\pipe\ggjourney-


def client_env(temp):
    env = {k: v for k, v in os.environ.items()
           if k != "CORE_AUTH_TOKEN" and not k.startswith("GG_CORE_")}
    env["CORE_AUTH_TOKEN"] = secrets.token_hex(32)
    env["GG_CORE_SOCKET_PATH"] = (PIPE_PREFIX + secrets.token_hex(8)
                                  if os.name == "nt" else str(Path(temp) / "gg-core.sock"))
    return env


def verdict(results):
    if any(v.startswith("FAIL") for v in results.values()):
        return "FAIL"
    return "PASS" if all(v == "PASS" for v in results.values()) else "INCOMPLETE"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--spec", required=True, type=Path)
    parser.add_argument("--receipt", required=True, type=Path)
    parser.add_argument("--daemon-log", type=Path, help="local daemon output (not in receipt)")
    args = parser.parse_args(argv)
    spec = json.loads(args.spec.read_text(encoding="utf-8"))
    stage = args.spec.parent.resolve()
    receipt = {"schema": "gg-core-standalone-journey-v1", "source_commit": spec.get("source_commit")}
    try:
        binary = verify_spec(spec, stage)
        receipt["binary_sha256"] = spec["binary_sha256"]
        with tempfile.TemporaryDirectory(prefix="ggjourney-") as temp:
            journey = Journey(binary, spec, stage, client_env(temp))
            journey.daemon_log = args.daemon_log
            try:
                receipt["steps"] = journey.run_all()
            finally:
                journey.stop()
        receipt["verdict"] = verdict(receipt["steps"])
    except (JourneyError, KeyError, ValueError, OSError) as exc:
        receipt["verdict"] = "FAIL"
        receipt["error"] = str(exc) if isinstance(exc, JourneyError) else type(exc).__name__
    args.receipt.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({"verdict": receipt["verdict"], "steps": receipt.get("steps", {})}, indent=2))
    return 0 if receipt["verdict"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
