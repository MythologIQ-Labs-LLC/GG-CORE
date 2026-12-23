#!/usr/bin/env python3
"""Real-model structured IPC/CLI gate using the hash-pinned journey spec.

No network or tool execution. Receipts contain outcomes, never prompts or
generated documents. A missing or failed cell cannot pass.
"""
import argparse
from daemon_json_contract import strict_document
from installed_runtime_pin import add_runtime_args, runtime_receipt
import json
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

import journey_cli as cli
from journey_spec import gpu_layers, verify_spec
from standalone_journey import Journey, client_env

SCHEMA = {"type": "object", "properties": {"color": {"type": "string", "enum": ["blue"]}},
          "required": ["color"], "additionalProperties": False}
TOOLS = {"schema_version": 1, "tools": [{"name": "lookup", "arguments": SCHEMA}]}
STEPS = ("identity", "ready", "schema_stdin", "schema_file", "tool_proposal",
         "no_tool", "wrong_auth", "missing_auth", "missing_model",
         "unsupported_schema", "token_exhaustion", "recovery")


def unique_pairs(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise cli.JourneyError("duplicate-output-key")
        out[key] = value
    return out


def require_complete(result, expected):
    if result.returncode != 0:
        raise cli.JourneyError("structured-request-refused")
    if not result.stdout or len(result.stdout) > 65538:
        raise cli.JourneyError("structured-output-size")
    try:
        value = json.loads(result.stdout.decode("utf-8"), object_pairs_hook=unique_pairs)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise cli.JourneyError("structured-invalid-json") from exc
    if value != expected:
        raise cli.JourneyError("structured-unexpected-value")


AUTH_ERROR = b"daemon refused authentication or the handshake"
REFUSALS = {
    "wrong_auth": AUTH_ERROR,
    "missing_auth": AUTH_ERROR,
    "missing_model": b"structured request refused (ModelNotLoaded)",
    "unsupported_schema": b"invalid or unsupported structured schema",
    "token_exhaustion": b"structured request refused (TokenLimit)",
}


def require_refusal(result, case):
    expected = b"structured: Protocol error: " + REFUSALS[case]
    if result.returncode != 1 or result.stdout:
        raise cli.JourneyError("structured-refusal-not-clean")
    legacy = b"structured: Protocol error: structured request refused (ExecutionFailed)"
    if case == "token_exhaustion" and result.stderr in (legacy, legacy + b"\n", legacy + b"\r\n"):
        return "REVIEW:generic-execution-failure"
    if result.stderr not in (expected, expected + b"\n", expected + b"\r\n"):
        raise cli.JourneyError("structured-refusal-not-clean")
    return "PASS"


class Gate:
    def __init__(self, journey, scratch):
        self.journey = journey
        self.schema = self.write(scratch / "schema.json", SCHEMA)
        self.tools = self.write(scratch / "tools.json", TOOLS)
        self.bad = self.write(scratch / "unsupported.json", {"type": "number"})
        self.prompt = scratch / "prompt.txt"
        self.prompt.write_text("Return a JSON object with color blue.", encoding="utf-8")
        self.model = journey.a["id"]

    @staticmethod
    def write(path, obj):
        path.write_text(json.dumps(obj), encoding="utf-8")
        return path

    def call(self, prompt=b"Return a JSON object with color blue.", *, schema=None,
             tools=False, file=False, env=None, model=None, max_tokens=128):
        args = ["structured", "--model", self.model if model is None else model,
                "--toolset" if tools else "--schema",
                str(self.tools if tools else schema or self.schema),
                "--temperature", "0", "--top-p", "1", "--top-k", "1",
                "--max-tokens", str(max_tokens), "--timeout-ms", "120000"]
        args += ["--prompt-file", str(self.prompt)] if file else ["--stdin"]
        return cli.invoke(self.journey.binary, self.journey.env if env is None else env,
                          args, timeout=130, stdin_bytes=None if file else prompt)

    def positive_and_negative(self):
        j = self.journey
        positive = {"color": "blue"}
        wrong = dict(j.env, CORE_AUTH_TOKEN=secrets.token_hex(32))
        missing = {k: v for k, v in j.env.items() if k != "CORE_AUTH_TOKEN"}
        return {
            "schema_stdin": lambda: require_complete(self.call(), positive),
            "schema_file": lambda: require_complete(self.call(file=True), positive),
            "tool_proposal": lambda: require_complete(
                self.call(b'Return {"tool":"lookup","arguments":{"color":"blue"}}.', tools=True),
                {"tool": "lookup", "arguments": positive}),
            "no_tool": lambda: require_complete(
                self.call(b'Return {"tool":"none"}.', tools=True), {"tool": "none"}),
            "wrong_auth": lambda: require_refusal(self.call(env=wrong), "wrong_auth"),
            "missing_auth": lambda: require_refusal(self.call(env=missing), "missing_auth"),
            "missing_model": lambda: require_refusal(
                self.call(model="absent-" + secrets.token_hex(8)), "missing_model"),
            "unsupported_schema": lambda: require_refusal(self.call(schema=self.bad), "unsupported_schema"),
            "token_exhaustion": lambda: require_refusal(self.call(max_tokens=1), "token_exhaustion"),
            "recovery": lambda: require_complete(self.call(), positive),
        }

    def run(self):
        j = self.journey
        j.run("identity", j.identity)
        if j.results["identity"] == "PASS":
            j.run("ready", j.serve)
        else:
            j.results["ready"] = "NOT_RUN:identity"
        if j.results["ready"] != "PASS":
            for name in STEPS[2:]:
                j.results[name] = "NOT_RUN:daemon-not-ready"
            return j.results
        steps = self.positive_and_negative()
        for name in STEPS[2:]:
            j.run(name, steps[name])
        return j.results


def gate_verdict(results):
    if any(value.startswith("FAIL") for value in results.values()):
        return "FAIL"
    if set(results) != set(STEPS):
        return "INCOMPLETE"
    return "PASS" if all(value == "PASS" for value in results.values()) else "INCOMPLETE"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--spec", required=True, type=Path)
    parser.add_argument("--receipt", required=True, type=Path)
    parser.add_argument("--daemon-log", type=Path, help="local daemon output (not in receipt)")
    add_runtime_args(parser)
    args = parser.parse_args(argv)
    receipt = {"schema": "gg-core-structured-cli-gate-v1"}
    try:
        spec = strict_document(args.spec.read_text(encoding="utf-8"), require_object=True)
        stage = args.spec.parent.resolve()
        binary = verify_spec(spec, stage)
        receipt["runtime_custody"] = runtime_receipt(args, binary, spec["source_commit"])
        receipt.update(source_commit=spec["source_commit"],
                       binary_sha256=spec["binary_sha256"],
                       model_sha256=spec["model_a"]["sha256"], n_gpu_layers=gpu_layers(spec))
        with tempfile.TemporaryDirectory(prefix="ggstructured-") as temp:
            journey = Journey(binary, spec, stage, client_env(temp))
            journey.daemon_log, journey.receipt_path = args.daemon_log, args.receipt
            try:
                receipt["steps"] = Gate(journey, Path(temp)).run()
            finally:
                journey.stop()
        receipt["verdict"] = gate_verdict(receipt["steps"])
    except (cli.JourneyError, KeyError, ValueError, TypeError, AttributeError, OverflowError,
            OSError, subprocess.SubprocessError) as exc:
        receipt["verdict"] = "FAIL"
        receipt["error"] = str(exc) if isinstance(exc, cli.JourneyError) else type(exc).__name__
    args.receipt.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n",
                            encoding="utf-8")
    print(json.dumps(receipt, indent=2, sort_keys=True))
    return 0 if receipt["verdict"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
