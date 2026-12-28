"""Inspect the historical reviewed 31-symbol C header; no API or ABI approval.

For the retained current SDK use sdk112_c_identity_gate.py header instead.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
BASELINE = HERE / "sdk112_header_baseline.json"
HEADER = HERE.parents[1] / "core-runtime/include/gg_core.h"
HISTORICAL_HEADER = HERE / "fixtures/sdk112/gg_core_31.h"
SCHEMA = "gg-core-c-header-source-snapshot/v1"
COMMENT = re.compile(r"/\*.*?\*/|//[^\n]*", re.S)
DEFINE = re.compile(r"^[ \t]*#[ \t]*define[ \t]+(\w+)([^\n]*)$", re.M)
DECL = re.compile(r"^([^\n;{}#]+?\b(core_\w+)\s*\([^;{}#]*\));", re.M)


def squash(s):
    return " ".join(s.split())


def snapshot(raw):
    # cbindgen's generated header is the bounded input; not a general C parser.
    text = raw.decode("utf-8")
    code = COMMENT.sub(lambda m: "\n" * m.group().count("\n") or " ", text)
    if re.search(r"\\\s*\n", code):
        raise ValueError("line continuations require a new header review")
    defines = {}
    for match in DEFINE.finditer(code):
        name, rest = match.groups()
        if name in defines or rest.startswith("("):
            raise ValueError(f"duplicate or function-like define: {name}")
        defines[name] = squash(rest)
    if defines.pop("GG_CORE_H", None) != "":
        raise ValueError("missing or changed GG_CORE_H guard")
    if not defines or any(not v for v in defines.values()):
        raise ValueError("unexpected empty object macro")
    decls = {}
    for decl, name in DECL.findall(code):
        if name in decls:
            raise ValueError(f"duplicate declaration: {name}")
        decls[name] = squash(decl) + ";"
    # Independent crosscheck avoids silently ignoring extra core_* declarations
    # unsupported by this simple parser (e.g. multiline return types).
    all_names = re.findall(r"\b(core_\w+)\s*\(", code)
    if not decls or len(all_names) != len(decls) or set(all_names) != set(decls):
        raise ValueError("unrecognized or duplicate core_* declaration")
    # Detect edits to types, enum values, preprocessor layout and declarations
    # not captured by the narrower named maps. Ignore only comments and repeated
    # whitespace, not token changes. Guard spelling is checked separately.
    no_defines = DEFINE.sub("", code)
    # Retain directive line boundaries, to avoid losing preprocessing meaning.
    normalized_lines = [squash(line) for line in no_defines.splitlines() if line.strip()]
    return {
        "raw_sha256": hashlib.sha256(raw).hexdigest(),
        "declarations": decls,
        "object_macros": defines,
        "nonmacro_source_sha256": hashlib.sha256(
            "\n".join(normalized_lines).encode("utf-8")
        ).hexdigest(),
    }


def inspect(raw, baseline):
    if baseline.get("schema") != SCHEMA:
        raise ValueError("unknown snapshot schema")
    original = baseline["snapshot"]
    if len(original["declarations"]) != 31 or len(original["object_macros"]) != 37:
        raise ValueError("review baseline is not the expected 31/37 inventory")
    if not re.fullmatch(r"[0-9a-f]{40}", baseline["source_commit"]):
        raise ValueError("invalid source pin")
    observed = snapshot(raw)
    changes = {}
    for key in ("declarations", "object_macros"):
        before, after = original[key], observed[key]
        changes[key] = {
            "added": sorted(after.keys() - before.keys()),
            "removed": sorted(before.keys() - after.keys()),
            "changed": sorted(n for n in before.keys() & after.keys() if before[n] != after[n]),
        }
    nonmacro_drift = original["nonmacro_source_sha256"] != observed["nonmacro_source_sha256"]
    drift = nonmacro_drift or any(v for group in changes.values() for v in group.values())
    return {
        "status": "REVIEW_REQUIRED" if drift else "SOURCE_SNAPSHOT_CONSISTENT",
        # No exit status or source match can imply a supported ABI.
        "abi_qualified": False,
        "source_commit": baseline["source_commit"],
        "header_sha256": observed["raw_sha256"],
        "raw_exact_match": observed["raw_sha256"] == original["raw_sha256"],
        "function_count": len(observed["declarations"]),
        "object_macro_count": len(observed["object_macros"]),
        "nonmacro_source_drift": nonmacro_drift,
        "changes": changes,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("header", type=Path, nargs="?", default=HISTORICAL_HEADER)
    args = p.parse_args()
    try:
        report = inspect(args.header.read_bytes(), json.loads(BASELINE.read_text(encoding="utf-8")))
    except (OSError, ValueError, KeyError, TypeError) as ex:
        print(f"header inventory refused: {ex}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0 if report["status"] == "SOURCE_SNAPSHOT_CONSISTENT" else 1


if __name__ == "__main__":
    raise SystemExit(main())
