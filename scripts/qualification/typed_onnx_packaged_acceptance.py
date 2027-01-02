#!/usr/bin/env python3
"""Offline packaged ONNX probe for operator-approved staged inputs only (#171).
No downloads or sandbox setup. Child auth uses the environment.
Receipts exclude model I/O, secrets, local paths and process logs."""
import argparse
from contextlib import nullcontext
from installed_runtime_pin import add_runtime_args, runtime_receipt
from onnx_fixture_pin import require_sibling_tokenizer, require_runtime_manifest, fixture_profile
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import subprocess
import stat
from daemon_json_contract import strict_document, version_has_feature
import tempfile

from journey_cli import JourneyError, finish_daemon
from typed_onnx_negative import NegativeError, unauthenticated_refused
from typed_onnx_readiness import wait_typed_ready

SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
MAX_SPEC = 1_048_576


class AcceptanceError(Exception):
    """Expected refusal with a stable, non-sensitive code."""


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for chunk in iter(lambda: data.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def checked_file(root, name, digest):
    if (not isinstance(name, str) or not name or Path(name).is_absolute()
            or "\\" in name or ":" in name or any(p in {"", ".", ".."} for p in name.split("/"))):
        raise AcceptanceError("invalid-relative-file")
    if not isinstance(digest, str) or SHA.fullmatch(digest) is None:
        raise AcceptanceError("invalid-expected-sha")
    root = root.resolve(strict=True)
    candidate = root / name
    resolved = candidate.resolve(strict=True)
    if (resolved != candidate or not resolved.is_relative_to(root)
            or not stat.S_ISREG(candidate.lstat().st_mode) or candidate.is_symlink()):
        raise AcceptanceError("file-outside-stage")
    if sha256_file(resolved) != digest:
        raise AcceptanceError("file-sha-mismatch")
    return resolved


def finite_vector(reply, dimension=384):
    if not isinstance(reply, dict) or reply.get("kind") != "embedding":
        raise AcceptanceError("embedding-shape")
    values = reply.get("vector")
    size = reply.get("dimensions")
    if type(size) is not int or size <= 0 or size != dimension or not isinstance(values, list):
        raise AcceptanceError("embedding-dimensions")
    if len(values) != dimension or any(
        not isinstance(x, (int, float)) or isinstance(x, bool) or not math.isfinite(x)
        for x in values
    ):
        raise AcceptanceError("embedding-values")
    return values


def cosine(a, b):
    dot = sum(x * y for x, y in zip(a, b))
    norms = math.sqrt(sum(x * x for x in a) * sum(y * y for y in b))
    if not math.isfinite(norms) or norms == 0:
        raise AcceptanceError("invalid-vector-norm")
    return dot / norms


def expected_classification(reply, label):
    if not isinstance(reply, dict) or reply.get("kind") != "classification":
        raise AcceptanceError("classification-shape")
    confidence = reply.get("confidence")
    if reply.get("label") != label or not isinstance(confidence, (int, float)):
        raise AcceptanceError("classification-label")
    if isinstance(confidence, bool) or not math.isfinite(confidence) or not 0 <= confidence <= 1:
        raise AcceptanceError("classification-confidence")


def invoke(binary, env, args, timeout=90):
    try:
        return subprocess.run(
            [str(binary), *args], env=env, capture_output=True, timeout=timeout,
            check=False, cwd=str(binary.parent),
        )
    except subprocess.TimeoutExpired as exc:
        raise AcceptanceError("command-timeout") from exc


def _invoke_probe(binary, env, args, timeout=5):
    # A hung listing is retried like any other not-yet-ready probe.
    try:
        return invoke(binary, env, args, timeout=timeout)
    except AcceptanceError:
        return subprocess.CompletedProcess(args, 1, b"", b"")


def typed(binary, env, mode, model, prompt):
    result = invoke(binary, env, [mode, "--model", model, "--text", prompt, "--timeout-ms", "60000"])
    if result.returncode != 0:
        raise AcceptanceError(f"{mode}-command-refused")
    try:
        return strict_document(result.stdout, require_object=True)
    except (ValueError, UnicodeError) as exc:
        raise AcceptanceError(f"{mode}-invalid-json") from exc


def required_refusal(result, phrase, name):
    if result.returncode != 1 or result.stdout or phrase.encode() not in result.stderr.lower():
        raise AcceptanceError(f"{name}-refusal-not-proven")


def verify_spec(spec, root):
    if (not isinstance(spec, dict) or not isinstance(spec.get("source_commit"), str)
            or COMMIT.fullmatch(spec["source_commit"]) is None):
        raise AcceptanceError("invalid-source-commit")
    binary = checked_file(root, spec["binary"], spec["binary_sha256"])
    if not binary.name.startswith("gg-core-cli"):
        raise AcceptanceError("wrong-cli-name")
    ids = set()
    for name in ("embedding", "classification"):
        entry = spec.get(name)
        if not isinstance(entry, dict) or not isinstance(entry.get("id"), str):
            raise AcceptanceError("invalid-model-entry")
        if not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", entry["id"]) or entry["id"] in ids:
            raise AcceptanceError("invalid-model-id")
        ids.add(entry["id"])
        model = checked_file(root, entry["model"], entry["model_sha256"])
        tokenizer = checked_file(root, entry["tokenizer"], entry["tokenizer_sha256"])
        manifest = checked_file(root, entry["manifest"], entry["manifest_sha256"])
        if model.suffix.lower() != ".onnx":
            raise AcceptanceError("not-onnx-model")
        if any(not isinstance(entry.get(k), str) or not entry[k].strip() for k in ("revision", "license")):
            raise AcceptanceError("unattributed-model")
        try:
            require_sibling_tokenizer(model, tokenizer)
            require_runtime_manifest(model, manifest, name, entry)
        except ValueError as exc:
            # Stable codes from controlled validators, not untrusted JSON.
            code = str(exc)
            if not code.startswith("onnx-"):
                code = "onnx-runtime-manifest-invalid"
            raise AcceptanceError(code) from exc
    return binary


def verify_version(binary, env, expected):
    result = invoke(binary, env, ["version", "--json"], timeout=10)
    if result.returncode:
        raise AcceptanceError("version-command-failed")
    try:
        version = strict_document(result.stdout)
    except ValueError as exc:
        raise AcceptanceError("version-invalid-json") from exc
    if (not version_has_feature(version, expected, "onnx")
            or version.get("name") != "GG-CORE" or version.get("protocol_version") != "V1"
            or not isinstance(version.get("version"), str) or not version["version"]):
        raise AcceptanceError("producer-identity-or-feature-mismatch")


def exercise_models(binary, env, spec):
    embed, classifier = spec["embedding"]["id"], spec["classification"]["id"]
    a = finite_vector(typed(binary, env, "embed", embed, "A man eats his lunch."))
    b = finite_vector(typed(binary, env, "embed", embed, "A person is eating a meal."))
    c = finite_vector(typed(binary, env, "embed", embed, "A rocket enters orbit."))
    if cosine(a, b) <= cosine(a, c):
        raise AcceptanceError("embedding-semantic-order")
    expected_classification(typed(binary, env, "classify", classifier,
                                  "I loved this movie."), "POSITIVE")
    expected_classification(typed(binary, env, "classify", classifier,
                                  "I hated this movie."), "NEGATIVE")
    refused = invoke(binary, env, ["classify", "--model", embed, "--text", "Example."])
    required_refusal(refused, "not supported", "wrong-task")
    denied_env = dict(env, CORE_AUTH_TOKEN=secrets.token_hex(32))
    denied = invoke(binary, denied_env, ["embed", "--model", embed, "--text", "Example."],
                    timeout=30)
    required_refusal(denied, "invalid handshake token", "wrong-auth")
    try:
        unauthenticated_refused(invoke, binary, env, embed)
    except NegativeError as exc:
        raise AcceptanceError(str(exc)) from exc
    finite_vector(typed(binary, env, "embed", embed, "A person is eating a meal."))
    return {"typed_embedding": "pass", "similarity_order": "pass",
            "typed_classification": "pass", "wrong_task": "pass", "wrong_auth": "pass",
            "missing_auth": "pass"}


def new_daemon_log(path, receipt):
    """Never append to or truncate an existing file, including input aliases."""
    if path is None:
        return nullcontext(subprocess.DEVNULL)
    if receipt is not None and Path(path).resolve() == Path(receipt).resolve():
        raise AcceptanceError("daemon-log-is-receipt")
    try:
        return Path(path).open("xb")
    except FileExistsError as exc:
        raise AcceptanceError("daemon-log-already-exists") from exc


def read_spec(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise AcceptanceError("invalid-spec-file")
    with path.open("rb") as stream:
        raw = stream.read(MAX_SPEC + 1)
    if len(raw) > MAX_SPEC:
        raise AcceptanceError("spec-too-large")
    return raw


def verified_input_pins(spec, spec_bytes):
    """Receipt of exact verified input digests; no paths or model content."""
    return {"spec_sha256": hashlib.sha256(spec_bytes).hexdigest(),
            "binary_sha256": spec["binary_sha256"],
            "models": {task: {key: spec[task][key] for key in
                              ("model_sha256", "tokenizer_sha256", "manifest_sha256")}
                       for task in ("embedding", "classification")}}


def run_checks(binary, spec, stage, timeout, stress=False, daemon_log=None, receipt=None):
    # A fresh endpoint/token tie the client to the daemon; no resource/sandbox overrides.
    env = {k: v for k, v in os.environ.items() if k != "CORE_AUTH_TOKEN" and not k.startswith("GG_CORE_")}
    env["CORE_AUTH_TOKEN"] = secrets.token_hex(32)
    with tempfile.TemporaryDirectory(prefix="gg171-") as temp:
        socket = (r"\\.\pipe\gg171-" + secrets.token_hex(8) if os.name == "nt"
                  else str(Path(temp) / "gg-core.sock"))
        env["GG_CORE_SOCKET_PATH"] = socket
        verify_version(binary, env, spec["source_commit"])
        args = [str(binary), "serve"]
        for task in ("embedding", "classification"):
            m = spec[task]
            args.extend(["--model", m["model"], "--model-id", m["id"]])
        with new_daemon_log(daemon_log, receipt) as log:
            daemon = subprocess.Popen(args, cwd=stage, env=env, stdout=log, stderr=log)
        try:
            failure = wait_typed_ready(_invoke_probe, binary, env, daemon, timeout,
                                       expected_models={spec["embedding"]["id"]: "embedding",
                                                        spec["classification"]["id"]: "text_classification"})
            if failure is not None:
                raise AcceptanceError(failure)
            checks = exercise_models(binary, env, spec)
            if stress:
                import typed_onnx_stress
                checks["stress"] = typed_onnx_stress.exercise(binary, env, spec, daemon)
            return checks
        finally:
            finish_daemon(daemon, 10, daemon_log, env["CORE_AUTH_TOKEN"])


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--stage", "--spec", "--receipt"):
        parser.add_argument(flag, type=Path, required=True)
    parser.add_argument("--startup-timeout", type=int, default=180)
    parser.add_argument("--stress", action="store_true")
    parser.add_argument("--require-approved-fixtures", action="store_true",
                        help="require the previously pinned MiniLM/DistilBERT artifact profile")
    parser.add_argument("--daemon-log", type=Path, help="new local daemon output file (must not exist; not in receipt)")
    add_runtime_args(parser)
    args = parser.parse_args(argv)
    receipt = {"schema": 1, "status": "FAIL", "scope": "offline_packaged_typed_onnx_functional",
               "not_proven": ["sandbox_containment", "cross_platform", "long_run",
                              "memory_reclamation", "release_qualification"]}
    # Reserve a fresh file before reading inputs. Exclusive creation refuses
    # existing files, including symlinks/hardlinks to pinned artifacts.
    # No failure path may truncate the spec, package, model, or prior receipt.
    try:
        args.receipt.parent.mkdir(parents=True, exist_ok=True)
        output = args.receipt.open("x", encoding="utf-8")
    except OSError:
        print("FAIL: typed ONNX receipt output unavailable or already exists")
        return 1
    with output:
        try:
            if not 1 <= args.startup_timeout <= 900:
                raise AcceptanceError("invalid-startup-timeout")
            spec_bytes = read_spec(args.spec)
            spec = strict_document(spec_bytes.decode("utf-8"))
            binary = verify_spec(spec, args.stage)
            receipt["runtime_custody"] = runtime_receipt(args, binary, spec["source_commit"])
            receipt["inputs"] = verified_input_pins(spec, spec_bytes)
            receipt["fixture_profile"] = fixture_profile(spec, args.stage.resolve())
            if receipt["fixture_profile"] != "historical-approved-baseline":
                receipt["not_proven"].append("approved_baseline_fixtures")
                if args.require_approved_fixtures:
                    raise AcceptanceError("approved-onnx-fixture-profile-required")
            receipt.update(source_commit=spec["source_commit"], binary_sha256=spec["binary_sha256"],
                           model_sha256={t: spec[t]["model_sha256"] for t in ("embedding", "classification")},
                           platform=platform.system())
            if args.stress:
                receipt["scope"] = "hosted_or_local_packaged_typed_onnx_bounded_stress"
            receipt["checks"] = run_checks(binary, spec, args.stage.resolve(), args.startup_timeout,
                                           args.stress, args.daemon_log, args.receipt)
            direct = receipt["checks"].get("stress", {}).get("daemon_contract", {})
            if not direct:
                receipt["not_proven"].append("direct_daemon_contract")
            for key in ("active_cancel", "deadline"):
                if direct.get(key) != "OBSERVED":
                    receipt["not_proven"].append("typed_" + key)
            isolation_key = "active_cross_connection_cancel_isolation"
            if direct.get(isolation_key) != "OBSERVED":
                receipt["not_proven"].append(isolation_key)
            receipt["not_proven"].extend(key for key in direct.get("not_proven", [])
                                         if key not in receipt["not_proven"])
            # Keep whatever actual checks completed, but fail the acceptance
            # receipt if any stage/package/spec pin changed during execution.
            try:
                if (read_spec(args.spec) != spec_bytes
                        or verify_spec(spec, args.stage) != binary
                        or runtime_receipt(args, binary, spec["source_commit"]) != receipt["runtime_custody"]
                        or fixture_profile(spec, args.stage.resolve()) != receipt["fixture_profile"]):
                    raise AcceptanceError("post-run-input-custody")
            except (AcceptanceError, ValueError, OSError, TypeError, KeyError) as exc:
                raise AcceptanceError("post-run-input-custody") from exc
            receipt["post_run_custody"] = "PASS"
            receipt["status"] = "PASS"
        except (AcceptanceError, JourneyError, OverflowError, ValueError, KeyError, OSError, TypeError,
                subprocess.SubprocessError) as exc:
            receipt["error_code"] = (str(exc) if isinstance(exc, (AcceptanceError, JourneyError))
                                     else "invalid-input-or-environment")
        output.write(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
    print(f"{receipt['status']}: typed ONNX packaged functional acceptance")
    return 0 if receipt["status"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
