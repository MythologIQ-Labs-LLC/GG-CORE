#!/usr/bin/env python3
"""Integrated standalone operator journey through the packaged CLI (#161, C2).

serve, infer/stream, chat-template marker family, concurrency, client-abort reclaim,
auth/path refusals (each must name its reason), typed ONNX embed/classify, A->B->A switch,
hard kill + restart, persisted status, reused-operation refusal, GGUF->ONNX->GGUF
cross-backend switch, S9 drain-timeout refusal. Offline, hash-pinned inputs; redacted
receipt (codes and input hashes only). Missing optional fixture or undeclared template =
NOT_RUN. ``--daemon-log`` is unredacted local daemon output, never part of the receipt.
"""
import argparse
from installed_runtime_pin import add_runtime_args, runtime_receipt
import json
import os
from pathlib import Path
import secrets
import re
from daemon_json_contract import strict_document, version_has_feature
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

import journey_cli as cli
import journey_template as template
import journey_typed as typed
from journey_spec import gpu_layers, input_record, verify_spec
from journey_cli import JourneyError

SEQUENCE = ("identity", "ready", "probes", "infer", "stream", "chat_template", "concurrency",
            "abort_reclaim", "auth_refusals", "path_refusals", "typed_onnx", "typed_classify",
            "switch_forward",
            "switch_back", "restart_status", "reused_operation", "switch_to_onnx",
            "switch_from_onnx", "drain_refusal")


class Journey:
    def __init__(self, binary, spec, stage, env):
        self.binary, self.spec, self.stage, self.env = binary, spec, stage, env
        self.results, self.daemon, self.ops, self.daemon_log = {}, None, {}, None
        self.receipt_path = None
        self.a, self.b = spec["model_a"], spec["model_b"]
        # A model may answer a raw prompt with nothing; its declared template is the contract.
        self.a_template = self.a.get("chat_template")

    def serves_a(self, code, **kw):
        cli.require_infer(self.binary, self.env, self.a["id"], code,
                          chat_template=self.a_template, **kw)

    def run(self, name, fn):
        try:
            outcome = fn()
            self.results[name] = outcome if isinstance(outcome, str) else "PASS"
        except JourneyError as exc:
            self.results[name] = "FAIL:" + str(exc)
        except (ValueError, KeyError, IndexError, TypeError, AttributeError, OverflowError) as exc:
            self.results[name] = "FAIL:malformed-" + type(exc).__name__
        except (OSError, subprocess.SubprocessError) as exc:
            self.results[name] = "FAIL:os-" + type(exc).__name__

    def serve(self):
        args = [str(self.binary), "serve", "--model", self.a["path"], "--model-id", self.a["id"]]
        extra = {k: str(v) for k, v in self.spec.get("daemon_env", {}).items()
                 if k.startswith("GG_CORE_") and k != "GG_CORE_SOCKET_PATH"}
        log = cli.open_log(self.daemon_log, self.receipt_path)
        self.daemon = subprocess.Popen(args, cwd=str(self.stage), env=dict(self.env, **extra),
                                       stdout=log, stderr=log)
        cli.wait_ready(self.binary, self.env, self.daemon, [self.a["id"]], 300)

    def identity(self):
        out = cli.invoke(self.binary, self.env, ["version", "--json"], timeout=15)
        report = strict_document(out.stdout, require_object=True) if out.returncode == 0 else {}
        sha = self.spec["source_commit"]
        if not isinstance(sha, str) or not re.fullmatch("[0-9a-f]{40}", sha) or report.get("commit") != sha:
            raise JourneyError("producer-commit-mismatch")
        if report.get("name") != "GG-CORE" or not version_has_feature(report, sha, "gguf"):
            raise JourneyError("producer-gguf-identity-mismatch")

    def probes(self):
        for probe in ("health", "live", "ready"):
            if cli.invoke(self.binary, self.env, [probe], timeout=30).returncode != 0:
                raise JourneyError("probe-" + probe)

    def concurrency(self):
        with ThreadPoolExecutor(3) as pool:
            runs = list(pool.map(lambda _: cli.infer(self.binary, self.env, self.a["id"],
                                                     chat_template=self.a_template), range(3)))
        if any(rc != 0 or size == 0 for rc, size in runs):
            raise JourneyError("concurrent-infer-failed")

    def abort_reclaim(self):
        # Abort as many streams as the daemon admits at once; a leaked slot
        # would leave the following request queued until its timeout.
        for _ in range(int(self.spec.get("max_concurrent", 2))):
            cli.abort_stream(self.binary, self.env, self.a["id"], chat_template=self.a_template)
        self.serves_a("infer-after-abort", timeout=120)

    def auth_refusals(self):
        load = ["models", "load", self.b["path"], "--id", "intruder"]
        wrong = dict(self.env, CORE_AUTH_TOKEN=secrets.token_hex(32))
        missing = {k: v for k, v in self.env.items() if k != "CORE_AUTH_TOKEN"}
        for env, code in ((wrong, "wrong-token"), (missing, "missing-token")):
            if not cli.refused(cli.invoke(self.binary, env, load, timeout=60), (cli.AUTH,)):
                raise JourneyError(code + "-not-refused")
        if "intruder" in cli.list_models(self.binary, self.env):
            raise JourneyError("unauthenticated-load-registered")

    def path_refusals(self):
        before = cli.list_models(self.binary, self.env)
        for rel, code, why in (("../outside.gguf", "traversal", cli.PATH_DENIED),
                               ("models", "directory", cli.NOT_A_FILE)):
            res = cli.invoke(self.binary, self.env, ["models", "load", rel, "--id", "bad"], timeout=60)
            if not cli.refused(res, (why,)):
                raise JourneyError(code + "-not-refused")
        if cli.list_models(self.binary, self.env) != before:
            raise JourneyError("refused-load-changed-registry")

    def switch(self, src, dst, key):
        handle = cli.list_models(self.binary, self.env)[src["id"]][0]
        op = self.ops[key] = secrets.token_hex(32)
        args = ["models", "switch", src["id"], str(handle), dst["path"], dst["id"],
                "--wait-ms", "60000", "--operation-id", op]
        if dst.get("chat_template") is not None:
            template.require_marker_family(self.stage / dst["path"], dst["chat_template"])
        if cli.invoke(self.binary, self.env, args, timeout=600).returncode != 0:
            raise JourneyError("switch-not-loaded")
        cli.wait_ready(self.binary, self.env, self.daemon, [dst["id"]], 120)
        cli.require_infer(self.binary, self.env, dst["id"], "target-does-not-serve",
                          chat_template=dst.get("chat_template"))
        cli.require_not_served(self.binary, self.env, cli.infer_args(src["id"]),
                               "source-still-served")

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
        if not cli.refused(cli.invoke(self.binary, self.env, args, timeout=120),
                           (cli.REUSED_OPERATION,)):
            raise JourneyError("reused-operation-not-refused")
        self.serves_a("source-lost-after-refusal")

    def run_all(self):
        steps = {
            "identity": self.identity, "ready": self.serve, "probes": self.probes,
            "infer": lambda: self.serves_a("infer-failed"),
            "stream": lambda: self.serves_a("stream-failed", stream=True),
            "chat_template": lambda: template.chat_template(self),
            "concurrency": self.concurrency, "abort_reclaim": self.abort_reclaim,
            "auth_refusals": self.auth_refusals, "path_refusals": self.path_refusals,
            "typed_onnx": lambda: typed.typed_onnx(self),
            "typed_classify": lambda: typed.typed_classify(self),
            "switch_forward": lambda: self.switch(self.a, self.b, "forward"),
            "switch_back": lambda: self.switch(self.b, self.a, "back"),
            "restart_status": self.restart_status, "reused_operation": self.reused_operation,
            "switch_to_onnx": lambda: typed.switch_to_onnx(self),
            "switch_from_onnx": lambda: typed.switch_from_onnx(self),
            "drain_refusal": lambda: typed.drain_refusal(self),
        }
        needs = {"switch_back": ("switch_forward",), "restart_status": ("switch_back",),
                 "reused_operation": ("restart_status",),
                 "switch_to_onnx": ("reused_operation", "typed_onnx"),
                 "switch_from_onnx": ("switch_to_onnx",),
                 "drain_refusal": ("switch_from_onnx",)}
        for name in SEQUENCE:
            blocked = [d for d in needs.get(name, ()) if self.results.get(d) != "PASS"]
            if name != "identity" and self.results.get("identity") != "PASS":
                self.results[name] = "NOT_RUN:needs-identity"
            elif name not in ("identity", "ready") and self.results.get("ready") != "PASS":
                self.results[name] = "NOT_RUN:daemon-not-ready"
            elif blocked:
                self.results[name] = "NOT_RUN:needs-" + blocked[0]
            else:
                self.run(name, steps[name])
        return self.results

    def stop(self):
        cli.finish_daemon(self.daemon, 30, self.daemon_log, self.env.get("CORE_AUTH_TOKEN"))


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
    if set(results) != set(SEQUENCE):
        return "INCOMPLETE"
    return "PASS" if all(v == "PASS" for v in results.values()) else "INCOMPLETE"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--spec", required=True, type=Path)
    parser.add_argument("--receipt", required=True, type=Path)
    parser.add_argument("--daemon-log", type=Path, help="local daemon output (not in receipt)")
    add_runtime_args(parser)
    args = parser.parse_args(argv)
    stage = args.spec.parent.resolve()
    receipt = {"schema": "gg-core-standalone-journey-v1"}
    try:
        spec = strict_document(args.spec.read_text(encoding="utf-8"), require_object=True)
        receipt["source_commit"] = spec.get("source_commit")
        binary = verify_spec(spec, stage)
        receipt["runtime_custody"] = runtime_receipt(args, binary, spec["source_commit"])
        receipt["binary_sha256"] = spec["binary_sha256"]
        receipt["inputs"] = input_record(spec)  # verified against the staged files above
        receipt["n_gpu_layers"] = gpu_layers(spec)
        with tempfile.TemporaryDirectory(prefix="ggjourney-") as temp:
            journey = Journey(binary, spec, stage, client_env(temp))
            journey.daemon_log, journey.receipt_path = args.daemon_log, args.receipt
            try:
                receipt["steps"] = journey.run_all()
            finally:
                journey.stop()
        receipt["verdict"] = verdict(receipt["steps"])
    except (JourneyError, KeyError, ValueError, TypeError, AttributeError, OverflowError,
            OSError, subprocess.SubprocessError) as exc:
        receipt["verdict"] = "FAIL"
        receipt["error"] = str(exc) if isinstance(exc, JourneyError) else type(exc).__name__
    args.receipt.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({"verdict": receipt["verdict"], "steps": receipt.get("steps", {})}, indent=2))
    return 0 if receipt["verdict"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
