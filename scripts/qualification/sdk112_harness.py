"""Helpers for the isolated Windows SDK qualification only; no model or release."""
import argparse
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from audit_windows_c_sdk_archive import header_symbols, audit
from audit_windows_pe_imports import analyze

MARKER = "      - name: Package\n        shell: bash\n        run: |\n"


def portable_step(workflow):
    source = workflow.read_text()
    if source.count(MARKER) != 1:
        raise ValueError("expected exact release Package step")
    block = source.split(MARKER, 1)[1].split("\n      - ", 1)[0]
    lines = block.splitlines()
    if any(line and not line.startswith("          ") for line in lines):
        raise ValueError("invalid Package step indentation")
    script = "\n".join(line[10:] for line in lines) + "\n"
    script = script.replace("${{ runner.os }}", "Windows")
    if "${{" in script:
        raise ValueError("unresolved workflow expression")
    if "audit_windows_c_sdk_archive.py" not in script or "gg_core.dll.lib" not in script:
        raise ValueError("missing C SDK archive check")
    return "set -euo pipefail\n" + script


def write_symbols(header, output):
    names = sorted(header_symbols(header.read_bytes()))
    output.write_text("".join(f"    (Sdk112Link)&{name},\n" for name in names),
                      encoding="utf-8")
    return len(names)


def verify_imports(header, dump):
    names = header_symbols(header.read_bytes())
    text = dump.read_text(encoding="utf-8-sig", errors="strict")
    # dumpbin /imports prints one indented line per imported name. Require
    # all header symbols; this is separate from the import library parser.
    if "gg_core.dll" not in text.lower():
        raise ValueError("consumer has no gg_core.dll import descriptor")
    observed = set(re.findall(r"\bcore_[A-Za-z0-9_]+\b", text))
    if names != observed:
        raise ValueError(f"C consumer imports mismatch: missing {sorted(names-observed)}, extra {sorted(observed-names)}")
    print(f"consumer imports {len(names)} public symbols")


def verify_exports(header, dump):
    expected = header_symbols(header.read_bytes())
    # dumpbin /exports emits ordinal, hint, RVA and name. Fail closed on
    # duplicate names, missing or extra core_* exports, and forwarded exports.
    text = dump.read_text(encoding="utf-8-sig", errors="strict")
    rows = re.findall(r"^[ \t]+\d+[ \t]+[0-9A-Fa-f]+[ \t]+[0-9A-Fa-f]+[ \t]+(core_\w+)[ \t]*$", text, re.M)
    tokens = re.findall(r"\bcore_\w+\b", text)
    if sorted(tokens) != sorted(rows) or len(rows) != len(set(rows)) or set(rows) != expected:
        raise ValueError("DLL export roster differs from exact regenerated header")
    print(f"DLL exports {len(rows)} public symbols")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    p = subs.add_parser("portable")
    p.add_argument("workflow", type=Path)
    p.add_argument("output", type=Path)
    p = subs.add_parser("symbols")
    p.add_argument("header", type=Path)
    p.add_argument("output", type=Path)
    p = subs.add_parser("verify-imports")
    p.add_argument("header", type=Path)
    p.add_argument("dump", type=Path)
    p = subs.add_parser("verify-exports")
    p.add_argument("header", type=Path)
    p.add_argument("dump", type=Path)
    p = subs.add_parser("dev-pe")
    p.add_argument("stage", type=Path)
    p = subs.add_parser("audit")
    p.add_argument("archive", type=Path)
    p.add_argument("stage", type=Path)
    args = parser.parse_args()
    if args.command == "portable":
        args.output.write_text(portable_step(args.workflow), encoding="utf-8", newline="\n")
    elif args.command == "symbols":
        print(f"generated {write_symbols(args.header, args.output)} public symbol references")
    elif args.command == "verify-imports":
        verify_imports(args.header, args.dump)
    elif args.command == "verify-exports":
        verify_exports(args.header, args.dump)
    elif args.command == "dev-pe":
        # Deliberately backend-less dev fixture. Strict release dependency
        # closure remains unchanged; signed staged runtime may be unused here.
        report = analyze(args.stage)
        allowed = {"msvcp140.dll", "vcomp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"}
        print(json.dumps(report, sort_keys=True))
        if report["missing_app_local"] or set(report["unreferenced_dlls"]) - allowed:
            raise ValueError("unexpected or missing application-local dependencies")
        print("Model-free PE dependency check passed; strict release closure not qualified")
    else:
        print(f"archive audit: {audit(args.archive, args.stage)} symbols")


if __name__ == "__main__":
    main()
