"""Historical 31-symbol C/C++ syntax probe; not DLL/ABI proof.

For the retained current SDK use sdk112_c_identity_gate.py header instead.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import sys

import sdk112_header_inventory as inventory


def syntax_check(compiler, std, language, include, source):
    if Path(compiler).name.lower() in ("cl", "cl.exe"):
        # MSVC does not accept source on stdin. /Zs is syntax-only; /WX
        # prevents a warning from silently replacing a strict probe failure.
        with tempfile.TemporaryDirectory(prefix="sdk112-msvc-") as temp:
            unit = Path(temp) / ("probe.c" if language == "c" else "probe.cpp")
            unit.write_text(source, encoding="utf-8")
            return subprocess.run(
                [compiler, "/nologo", "/Zs", "/W3", "/WX", "/std:" + std,
                 "/TC" if language == "c" else "/TP", "/I" + str(include),
                 str(unit)], text=True, check=False, capture_output=True, timeout=30,
            )
    return subprocess.run(
        [compiler, "-std=" + std, "-Wall", "-Wextra", "-Werror",
         "-pedantic-errors", "-fsyntax-only", "-x", language,
         "-I", str(include), "-"],
        input=source, text=True, check=False, capture_output=True, timeout=10,
    )


def run(header, cc, cxx):
    raw = header.read_bytes()
    baseline = json.loads(inventory.BASELINE.read_text(encoding="utf-8"))
    report = inventory.inspect(raw, baseline)
    if report["status"] != "SOURCE_SNAPSHOT_CONSISTENT" or not report["raw_exact_match"]:
        raise ValueError("compile probe requires exact baseline header")
    names = baseline["snapshot"]["declarations"]
    macros = baseline["snapshot"]["object_macros"]
    with tempfile.TemporaryDirectory(prefix="sdk112-header-") as temp:
        include = Path(temp)
        (include / "gg_core.h").write_bytes(raw)
        probe = '#include "gg_core.h"\nvoid exercise(void) {\n' + "".join(
            f"    (void)&{n};\n" for n in names
        ) + "}\n"
        modes = [(cc, "c11", "c"), (cxx, "c++17", "c++")]
        for compiler, std, lang in modes:
            result = syntax_check(compiler, std, lang, include, probe)
            if result.returncode:
                raise ValueError(f"{lang} public declaration probe failed: {result.stderr}")
        # One collision at a time, with a without-header control for each so
        # unrelated invalid identifiers cannot masquerade as collisions.
        collisions = []
        for macro in macros:
            standalone = f"enum {{ {macro} = 1 }};\n"
            control = syntax_check(cc, "c11", "c", include, standalone)
            if control.returncode:
                raise ValueError(f"collision control failed for {macro}: {control.stderr}")
            with_header = syntax_check(cc, "c11", "c", include,
                                       '#include "gg_core.h"\n' + standalone)
            if not with_header.returncode:
                raise ValueError(f"expected consumer collision not observed: {macro}")
            collisions.append(macro)
    return {
        "status": "SOURCE_ONLY_PROBE_COMPLETE",
        "header_sha256": report["header_sha256"],
        "declaration_reference_count": len(names),
        "c11_syntax": "PASS",
        "cxx17_syntax": "PASS",
        "macro_collision_controls_passed": len(collisions),
        "macro_collisions_observed": collisions,
        "abi_qualified": False,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--header", type=Path, default=inventory.HISTORICAL_HEADER)
    p.add_argument("--cc", default="gcc")
    p.add_argument("--cxx", default="g++")
    args = p.parse_args()
    try:
        report = run(args.header, args.cc, args.cxx)
    except (OSError, subprocess.SubprocessError, ValueError) as ex:
        print(f"header source probe failed: {ex}", file=sys.stderr)
        return 1
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
