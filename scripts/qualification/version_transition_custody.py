#!/usr/bin/env python3
"""Model-free replay of copied Windows distinct-version transition evidence.

No installation, process execution, pointer mutation, signature attestation, or
release qualification is performed. See docs/integration/VERSION_TRANSITION_CUSTODY.md.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import stat
import sys

SCHEMA = "gg-core-version-transition-custody/v1"
MANIFEST = "gg-core-package.json"
SUMS = "SHA256SUMS"
HEADER = "gg_core.h"
CLI = "gg-core-cli.exe"
LAUNCHER = "bin/gg-core-cli.cmd"
SENTINELS = tuple(f"{name}/qualification-sentinel" for name in ("models", "tokenizers", "state"))
HEX40 = re.compile(r"[0-9a-f]{40}")
HEX64 = re.compile(r"[0-9a-f]{64}")
VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?")
STAGES = (
    ("predecessor_installed", "install", "old", None, "old"),
    ("successor_installed", "install", "new", "old", "new"),
    ("corrupt_target_refused", "rollback", "new", "old", "old"),
    ("target_restored", "restore", "new", "old", "old"),
    ("rolled_back", "rollback", "old", "new", "old"),
    ("rolled_forward", "rollback", "new", "old", "new"),
)
CONTRACT_FIELDS = ("version", "commit", "target", "features", "label", "authenticode")


class CustodyError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise CustodyError(message)


def unique_object(pairs):
    data = {}
    for key, value in pairs:
        require(key not in data, "duplicate JSON key: " + key)
        data[key] = value
    return data


def reject_constant(name):
    raise CustodyError("nonfinite JSON value: " + name)


def parse_json(raw):
    return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_object,
                      parse_constant=reject_constant)


def object_fields(obj, fields, context):
    require(isinstance(obj, dict) and set(obj) == set(fields), context + ": unexpected or missing fields")


def hex_value(value, regex):
    return isinstance(value, str) and regex.fullmatch(value) is not None


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def regular(path, directory=False):
    info = path.lstat()
    # Reject symlinks/reparse points before recursing, including junctions on Windows.
    require(not (getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)),
            "reparse point: " + str(path))
    require((stat.S_ISDIR if directory else stat.S_ISREG)(info.st_mode),
            "unexpected file type: " + str(path))
    return info


def file_info(path):
    before = regular(path)
    h = hashlib.sha256()
    count = 0
    with path.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            h.update(chunk)
            count += len(chunk)
    after = regular(path)
    require((before.st_size, before.st_mtime_ns, before.st_ino) ==
            (after.st_size, after.st_mtime_ns, after.st_ino) and count == after.st_size,
            "file changed while hashing: " + str(path))
    return {"sha256": h.hexdigest(), "size": count}


def safe_rel(value):
    return (isinstance(value, str) and value and not value.startswith("/") and
            all(re.fullmatch(r"[A-Za-z0-9._-]+", part) and part not in (".", "..") and
                not part.endswith((".", " ")) for part in value.split("/")) and
            PurePosixPath(value).as_posix() == value)


def inventory(root):
    regular(root, directory=True)
    files = {}
    folded = set()

    def walk(directory, base=""):
        regular(directory, directory=True)
        for item in sorted(directory.iterdir(), key=lambda p: p.name):
            name = base + item.name
            require(safe_rel(name) and name.casefold() not in folded, "unsafe or duplicate path: " + name)
            folded.add(name.casefold())
            info = item.lstat()
            if stat.S_ISDIR(info.st_mode):
                walk(item, name + "/")
            else:
                files[name] = file_info(item)
    walk(root)
    return files


def inventory_sha(files):
    return digest(json.dumps(files, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii"))


def read_checked(path, recorded):
    data = path.read_bytes()
    require(recorded == {"sha256": digest(data), "size": len(data)}, "bytes changed since inventory: " + str(path))
    return data


def read_item(root, files, name):
    require(name in files, "missing captured file: " + name)
    return read_checked(root / name, files[name])


def validate_plan(plan):
    object_fields(plan, ("schema", "old", "new", "launcher_sha256", "sentinels"), "plan")
    require(plan["schema"] == SCHEMA, "unsupported plan schema")
    for role in ("old", "new"):
        package = plan[role]
        object_fields(package, (*CONTRACT_FIELDS, "manifest_sha256", "cli_sha256"), role)
        require(isinstance(package["version"], str) and VERSION.fullmatch(package["version"]), "invalid version")
        require(hex_value(package["commit"], HEX40), "invalid commit")
        require(package["target"] == "windows-x86_64", "out-of-scope target")
        require(isinstance(package["features"], list) and all(isinstance(x, str) and re.fullmatch(r"[a-z0-9-]+", x) for x in package["features"]) and
                len(set(package["features"])) == len(package["features"]), "invalid features")
        require(package["label"] in ("dev", "release"), "invalid label")
        require(package["authenticode"] in (("not-checked",) if package["label"] == "dev" else
                                            ("verified", "unsigned-override")), "invalid signature label")
        for key in ("manifest_sha256", "cli_sha256"):
            require(hex_value(package[key], HEX64), "invalid " + key)
    require(plan["old"]["version"] != plan["new"]["version"], "same-version substitution is not a transition")
    require(plan["old"]["commit"] != plan["new"]["commit"], "source commits must be distinct")
    require(hex_value(plan["launcher_sha256"], HEX64), "invalid launcher pin")
    object_fields(plan["sentinels"], SENTINELS, "sentinels")
    require(all(hex_value(value, HEX64) for value in plan["sentinels"].values()), "invalid sentinel pin")


def package_inventory(root, files, prefix, expected, corrupted=False):
    manifest_name = prefix + MANIFEST
    manifest_data = read_item(root, files, manifest_name)
    require(digest(manifest_data) == expected["manifest_sha256"], "manifest pin mismatch: " + prefix)
    manifest = parse_json(manifest_data)
    require(isinstance(manifest, dict) and manifest.get("schema") == "gg-core-offline-package/v1" and
            manifest.get("name") == "GG-CORE", "unexpected manifest schema/name")
    for field in CONTRACT_FIELDS:
        require(manifest.get(field) == expected[field], "manifest identity mismatch: " + field)
    require(isinstance(manifest.get("files"), list), "invalid manifest files")
    declared = {}
    lower = {MANIFEST.casefold(), SUMS.casefold()}
    for entry in manifest["files"]:
        object_fields(entry, ("path", "sha256", "size"), "manifest entry")
        path = entry["path"]
        require(safe_rel(path) and path.casefold() not in lower, "unsafe/duplicate manifest path")
        lower.add(path.casefold())
        require(hex_value(entry["sha256"], HEX64) and type(entry["size"]) is int and entry["size"] >= 0,
                "invalid manifest file identity")
        declared[path] = {"sha256": entry["sha256"], "size": entry["size"]}
    require(HEADER in declared and CLI in declared, "required header/CLI missing")
    require(declared[CLI]["sha256"] == expected["cli_sha256"], "CLI pin mismatch")
    sums = {}
    sums_text = read_item(root, files, prefix + SUMS).decode("utf-8")
    require("\r" not in sums_text, "SHA256SUMS must use LF")
    for line in sums_text.rstrip("\n").split("\n"):
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        require(match is not None, "malformed SHA256SUMS")
        sha, path = match.groups()
        require(safe_rel(path) and path not in sums, "invalid/duplicate checksum path")
        sums[path] = sha
    wanted_sums = {name: info["sha256"] for name, info in declared.items()}
    wanted_sums[MANIFEST] = expected["manifest_sha256"]
    require(sums == wanted_sums, "SHA256SUMS does not match manifest")
    actual = {name[len(prefix):]: info for name, info in files.items() if name.startswith(prefix)}
    require(set(actual) == set(declared) | {MANIFEST, SUMS}, "installed package inventory mismatch: " + prefix)
    wrong = {name for name, info in declared.items() if actual[name] != info}
    require(wrong == ({HEADER} if corrupted else set()), "unexpected package damage/restoration state: " + prefix)
    if corrupted:
        require(actual[HEADER]["sha256"] != declared[HEADER]["sha256"], "header digest did not change")
    return actual


def replay(root, plan, files):
    validate_plan(plan)
    used = set()
    baseline = {}
    observations = []
    for stage, action, active, previous, target in STAGES:
        prefix = stage + "/"
        scoped = {name[len(prefix):]: info for name, info in files.items() if name.startswith(prefix)}
        pointers = {"current": active, "previous": previous}
        for name, role in pointers.items():
            path = "install/" + name + ".txt"
            if role is None:
                require(path not in scoped, stage + ": previous must not exist in fresh install")
                continue
            require(read_item(root, files, prefix + path) == (plan[role]["version"] + "\n").encode("ascii"),
                    stage + ": wrong pointer bytes: " + name)
            used.add(prefix + path)
        launcher = "install/" + LAUNCHER
        require(scoped.get(launcher, {}).get("sha256") == plan["launcher_sha256"], stage + ": launcher pin mismatch")
        used.add(prefix + launcher)
        launcher_json = parse_json(read_item(root, files, prefix + "launcher.json"))
        require(isinstance(launcher_json, dict) and launcher_json.get("name") == "GG-CORE", "wrong launcher name")
        for field in ("version", "commit", "target", "features"):
            require(launcher_json.get(field) == plan[active][field], stage + ": launcher identity mismatch: " + field)
        require(launcher_json.get("protocol_version") == "V1",
                stage + ": wrong launcher protocol version")
        used.add(prefix + "launcher.json")
        receipt = parse_json(read_item(root, files, prefix + "command.json"))
        object_fields(receipt, ("action", "target", "result", "launcher_exit_code", "diagnostic"), "command receipt")
        refused = stage == "corrupt_target_refused"
        require(receipt["action"] == action and receipt["target"] == plan[target]["version"] and
                receipt["result"] == ("REFUSED" if refused else "COMPLETED") and
                type(receipt["launcher_exit_code"]) is int and receipt["launcher_exit_code"] == 0,
                stage + ": command observation mismatch")
        diagnostic = receipt["diagnostic"]
        require(isinstance(diagnostic, str) and
                ((diagnostic.startswith("target " + plan["old"]["version"] + " failed verification (") and
                 "digest mismatch: " + HEADER in diagnostic and
                 diagnostic.endswith("); current stays " + plan["new"]["version"])) if refused else diagnostic == ""),
                stage + ": missing refusal diagnostic or unexpected positive diagnostic")
        used.add(prefix + "command.json")
        for name, pin in plan["sentinels"].items():
            path = "data/" + name
            require(scoped.get(path, {}).get("sha256") == pin, stage + ": missing/changed sentinel: " + name)
            used.add(prefix + path)
        for role in (("old",) if previous is None else ("old", "new")):
            package_prefix = prefix + "install/" + plan[role]["version"] + "/"
            actual = package_inventory(root, files, package_prefix, plan[role], corrupted=refused and role == "old")
            if role not in baseline:
                baseline[role] = actual
            expected = baseline[role]
            require({name for name in actual if actual[name] != expected[name]} ==
                    ({HEADER} if refused and role == "old" else set()), stage + ": package snapshot drift")
            used.update(package_prefix + name for name in actual)
        observations.append({"stage": stage, "current": plan[active]["version"],
                             "previous": plan[previous]["version"] if previous else None,
                             "launcher_commit": plan[active]["commit"], "sentinels": len(SENTINELS)})
    require(used == set(files), "unexpected captured files or phases")
    return observations


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("index", "verify"))
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--plan", type=Path)
    parser.add_argument("--plan-sha256")
    parser.add_argument("--bundle-sha256")
    args = parser.parse_args(argv)
    try:
        files = inventory(args.bundle)
        observed = inventory_sha(files)
        if args.mode == "index":
            require(args.plan is None and args.plan_sha256 is None and args.bundle_sha256 is None, "index takes bundle only")
            report = {"bundle_sha256": observed, "file_count": len(files), "status": "HOLD", "release_authorized": False}
        else:
            require(args.plan is not None and hex_value(args.plan_sha256, HEX64) and
                    hex_value(args.bundle_sha256, HEX64), "verify requires independently supplied plan and bundle SHA-256 pins")
            require(observed == args.bundle_sha256, "captured bundle digest mismatch")
            regular(args.plan)
            raw = args.plan.read_bytes()
            require(digest(raw) == args.plan_sha256, "plan digest mismatch")
            observations = replay(args.bundle, parse_json(raw), files)
            require(inventory(args.bundle) == files, "bundle changed during verification")
            report = {"status": "HOLD", "custody_consistent": True, "evidence_attested": False,
                      "release_authorized": False, "application_state_migration": "NOT_RUN",
                      "bundle_sha256": observed, "plan_sha256": args.plan_sha256, "observations": observations}
        print(json.dumps(report, sort_keys=True))
        return 0
    except (CustodyError, OSError, ValueError, UnicodeError) as error:
        print(json.dumps({"status": "HOLD", "custody_consistent": False,
                          "release_authorized": False, "reason": str(error)}, sort_keys=True))
        return 1


if __name__ == "__main__":
    sys.exit(main())
