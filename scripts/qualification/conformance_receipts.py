#!/usr/bin/env python3
"""GG-CORE #114 source/installed conformance claims, never release authorization.

No network calls or implicit execution. Evidence is caller-supplied and
independently unauthenticated: RECORDED_PASS is not verified acceptance.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re

SHA40 = re.compile(r"[0-9a-f]{40}\Z")
SHA64 = re.compile(r"[0-9a-f]{64}\Z")
PLATFORMS = {"any", "linux", "windows", "macos"}
STATUSES = {"PASS", "FAIL", "NOT_RUN", "UNSUPPORTED"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        require(key not in obj, "duplicate JSON key")
        obj[key] = value
    return obj


def finite_float(value):
    number = float(value)
    require(math.isfinite(number), "non-finite JSON number")
    return number


def reject_constant(_value):
    raise ValueError("non-JSON numeric constant")


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"),
                      object_pairs_hook=unique_object, parse_float=finite_float,
                      parse_constant=reject_constant)


def validate_manifest(manifest):
    require(isinstance(manifest, dict), "manifest must be an object")
    require(type(manifest.get("schema_version")) is int and manifest["schema_version"] == 1,
            "manifest schema_version must be integer 1")
    cases = manifest.get("cases")
    require(isinstance(cases, list) and cases, "nonempty cases required")
    seen = set()
    for row in cases:
        require(isinstance(row, dict), "invalid case")
        ident = row.get("id")
        require(isinstance(ident, str) and re.fullmatch(r"[a-z0-9_]+", ident), "invalid case ID")
        require(ident not in seen, "duplicate case ID: " + ident)
        seen.add(ident)
        require(row.get("interface") in ("embedded_rust", "ipc", "ffi", "python", "cli"),
                "invalid interface: " + ident)
        require(row.get("tier") in ("source", "installed"), "invalid tier: " + ident)
        require(isinstance(row.get("platform"), str) and row["platform"] in PLATFORMS,
                "invalid platform: " + ident)
        flags = row.get("features")
        require(isinstance(flags, list) and all(isinstance(f, str) and f for f in flags),
                "invalid features: " + ident)
        require(len(flags) == len(set(flags)), "duplicate feature: " + ident)
        require(type(row.get("model_required")) is bool, "model_required boolean: " + ident)
    return {row["id"]: row for row in cases}


def file_hash(path, claimed, label):
    require(isinstance(claimed, str) and SHA64.fullmatch(claimed) is not None,
            label + " SHA-256 missing/invalid")
    require(isinstance(path, str) and path, label + " path missing")
    file = Path(path)
    require(file.is_file(), label + " file missing")
    digest = hashlib.sha256()
    with file.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    require(digest.hexdigest() == claimed, label + " content hash mismatch")
    return claimed


def report(manifest, submitted, source_sha):
    require(isinstance(source_sha, str) and SHA40.fullmatch(source_sha) is not None,
            "exact 40-character source_sha required")
    cases = validate_manifest(manifest)
    require(isinstance(submitted, list), "evidence must be a list")
    entries = {}
    for item in submitted:
        require(isinstance(item, dict), "invalid evidence entry")
        ident = item.get("id")
        require(isinstance(ident, str) and ident in cases, "unknown case ID")
        require(ident not in entries, "duplicate evidence entry: " + ident)
        declaration = cases[ident]
        require(item.get("source_sha") == source_sha, "stale source SHA: " + ident)
        state = item.get("status")
        require(isinstance(state, str) and state in STATUSES,
                "invalid status: " + ident)
        platform = item.get("platform")
        require(isinstance(platform, str) and platform in PLATFORMS - {"any"},
                "actual platform required: " + ident)
        require(declaration["platform"] in ("any", platform), "wrong platform: " + ident)
        require(item.get("features") == declaration["features"], "feature mismatch: " + ident)
        for key in ("evidence_ref", "model_license_ref", "owner_decision_ref"):
            value = item.get(key)
            require(value is None or isinstance(value, str), "invalid reference: " + key)
        if state == "PASS":
            if "required_cli_target" in declaration:
                require(item.get("observed_target") == declaration["required_cli_target"],
                        "wrong or missing CLI target: " + ident)
            require(isinstance(item.get("evidence_ref"), str) and item["evidence_ref"].strip(),
                    "PASS needs evidence_ref: " + ident)
            if (declaration["tier"] == "installed" or item.get("binary_path") is not None
                    or item.get("binary_sha256") is not None):
                file_hash(item.get("binary_path"), item.get("binary_sha256"), "binary")
            if (declaration["model_required"] or item.get("model_path") is not None
                    or item.get("model_sha256") is not None):
                file_hash(item.get("model_path"), item.get("model_sha256"), "model")
                if declaration["tier"] == "installed":
                    require(isinstance(item.get("model_license_ref"), str)
                            and item["model_license_ref"].strip(),
                            "installed model PASS needs license review reference: " + ident)
        elif state == "UNSUPPORTED":
            require(isinstance(item.get("owner_decision_ref"), str)
                    and item["owner_decision_ref"].strip(),
                    "UNSUPPORTED requires owner disposition: " + ident)
        entries[ident] = item

    outcomes = []
    counts = {"RECORDED_PASS": 0, "FAIL": 0, "NOT_RUN": 0, "UNSUPPORTED": 0}
    for ident, definition in cases.items():
        item = entries.get(ident)
        status = "NOT_RUN" if item is None else (
            "RECORDED_PASS" if item["status"] == "PASS" else item["status"])
        counts[status] += 1
        outcomes.append({
            "id": ident, "interface": definition["interface"],
            "tier": definition["tier"], "platform": definition["platform"],
            "actual_platform": None if item is None else item["platform"],
            "features": definition["features"], "status": status,
            "binary_sha256": None if item is None or status != "RECORDED_PASS"
                             else item.get("binary_sha256"),
            "model_sha256": None if item is None or status != "RECORDED_PASS"
                            else item.get("model_sha256"),
            "model_license_ref": None if item is None else item.get("model_license_ref"),
            "owner_decision_ref": None if item is None else item.get("owner_decision_ref"),
            "evidence_ref": None if item is None else item.get("evidence_ref"),
        })
        if "required_cli_target" in definition:
            outcomes[-1]["required_cli_target"] = definition["required_cli_target"]
            outcomes[-1]["observed_target"] = (
                item["observed_target"] if status == "RECORDED_PASS" else None)
    return {
        "schema_version": 1,
        "source_sha": source_sha,
        "status": "HOLD",
        "release_authorized": False,
        "evidence_attested": False,
        "counts": counts,
        "cases": outcomes,
    }


def platform_matrix(manifest):
    """Expand the bundled inventory for #112. Platform coverage alone cannot
    attest OS version, architecture, accelerator, ABI or the #160 model cells.
    """
    supplied = validate_manifest(manifest)
    baseline = read_json(Path(__file__).with_name("conformance_inventory.json"))
    for ident, required in validate_manifest(baseline).items():
        require(supplied.get(ident) == required, "missing or modified required case: " + ident)
    rows = []
    platforms = ("windows", "linux", "macos")
    for case in supplied.values():
        if case["platform"] != "any":
            rows.append(dict(case))
            continue
        for platform in platforms:
            rows.append(dict(case, id=case["id"] + "_" + platform, platform=platform))
    for platform in platforms:
        for interface in ("embedded_rust", "ipc"):
            rows.append(dict(id=interface + "_external_installed_" + platform,
                             platform=platform, interface=interface, tier="installed",
                             features=[], model_required=False))
    # Rust std::env::consts::ARCH spells Apple arm64 as aarch64.
    for row in rows:
        if row["interface"] == "cli" and row["tier"] == "installed":
            arch = "aarch64" if row["platform"] == "macos" else "x86_64"
            row["required_cli_target"] = row["platform"] + "-" + arch
    expanded = dict(manifest, cases=rows)
    validate_manifest(expanded)
    return expanded


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=Path(__file__).with_name("conformance_inventory.json"))
    parser.add_argument("--platform-matrix", action="store_true",
                        help="expand generic cases by OS and require installed Rust and IPC cases")
    parser.add_argument("--v1-windows-scope", action="store_true",
                        help="explicit Windows-only v1 scope (2026-12-23 owner decision); retain full matrix")
    parser.add_argument("--evidence", type=Path, help="JSON list of caller-provided evidence assertions")
    parser.add_argument("--source-sha", required=True)
    parser.add_argument("--fail-on-incomplete", action="store_true")
    args = parser.parse_args(argv)
    if args.v1_windows_scope and not args.platform_matrix:
        parser.error("--v1-windows-scope requires --platform-matrix")
    try:
        manifest = read_json(args.manifest)
        if args.platform_matrix:
            manifest = platform_matrix(manifest)
        evidence = read_json(args.evidence) if args.evidence else []
        output = report(manifest, evidence, args.source_sha)
    except (ValueError, OSError, RecursionError) as exc:
        parser.error(str(exc))
    required = output["cases"]
    if args.v1_windows_scope:
        required = [row for row in output["cases"] if row["platform"] == "windows"]
        deferred = [row for row in output["cases"] if row["platform"] != "windows"]
        for row in required:
            row["v1_scope"] = "REQUIRED"
        for row in deferred:
            row["v1_scope"] = "DEFERRED_PLATFORM"
        output["v1_scope"] = {
            "required_platform": "windows",
            "policy_ref": "docs/release/V1_MILESTONE_GATES.md#linux-and-kubernetes-owner-decision-2026-12-23",
            "required_counts": {k: sum(row["status"] == k for row in required) for k in output["counts"]},
            "deferred_counts": {k: sum(row["status"] == k for row in deferred) for k in output["counts"]},
        }
    print(json.dumps(output, indent=2, sort_keys=True, allow_nan=False))
    if args.fail_on_incomplete and not all(row["status"] == "RECORDED_PASS" for row in required):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
