"""Packaged CLI status quantile acceptance for the proposed #268 contract."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess


KEYS = ("p50_latency_ms", "p95_latency_ms", "p99_latency_ms")


def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate status key")
        result[key] = value
    return result


def reject_constant(_):
    raise ValueError("non-JSON constant")


def validate_status(machine, human):
    payload = json.loads(machine, object_pairs_hook=unique_pairs,
                         parse_constant=reject_constant)
    if not isinstance(payload, dict) or payload.get("health") != "healthy":
        raise ValueError("healthy status required")
    stats = payload.get("requests")
    if not isinstance(stats, dict) or any(k not in stats or stats[k] is not None for k in KEYS):
        raise ValueError("explicit null quantiles required")
    avg = stats.get("avg_latency_ms")
    if type(avg) not in (int, float) or not math.isfinite(avg) or avg < 0:
        raise ValueError("finite nonnegative average required")
    lines = [line.strip() for line in human.splitlines() if line.strip().startswith("Latency:")]
    if len(lines) != 1 or not re.fullmatch(
            r"Latency:\s+Avg \d+\.\dms\s+P50 N/A\s+P95 N/A\s+P99 N/A", lines[0]):
        raise ValueError("human status must report unavailable quantiles")


def digest(binary):
    with binary.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def check_packaged_status(binary, expected_sha256, socket):
    """Invoke an operator-selected packaged binary against an existing daemon."""
    binary = Path(binary).resolve(strict=True)
    if not binary.is_file() or not re.fullmatch(r"[0-9a-f]{64}", expected_sha256):
        raise ValueError("regular binary and expected SHA-256 required")
    if not socket or not os.environ.get("CORE_AUTH_TOKEN"):
        raise ValueError("explicit socket and existing auth token required")
    env = dict(os.environ, GG_CORE_SOCKET_PATH=socket)
    env.pop("GG_CORE_ALLOW_INSECURE_NO_AUTH", None)
    outputs = []
    for args in (("status", "--json"), ("status",)):
        if digest(binary) != expected_sha256:
            raise ValueError("binary hash mismatch")
        result = subprocess.run([str(binary), *args], env=env, capture_output=True,
                                encoding="utf-8", check=False, timeout=60)
        if result.returncode != 0 or result.stderr:
            raise ValueError("status invocation failed or emitted diagnostics")
        if digest(binary) != expected_sha256:
            raise ValueError("binary hash changed during invocation")
        outputs.append(result.stdout)
    validate_status(*outputs)
    return {"result": "PASS", "scope": "packaged_status_quantiles_only",
            "binary_sha256": expected_sha256, "release_qualified": False,
            "daemon_identity_verified": False}


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("sha256")
    parser.add_argument("socket")
    args = parser.parse_args()
    try:
        print(json.dumps(check_packaged_status(args.binary, args.sha256, args.socket)))
    except (ValueError, OSError, OverflowError, subprocess.TimeoutExpired):
        parser.exit(1, "FAIL: packaged status quantile contract\n")
