"""#112 exact reviewed header delta and producer identity source controls.

No source-only result or supplied header proves native generation or ABI
qualification. The native run must regenerate the header and supply that file.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

import sdk112_header_inventory as inventory
from sdk112_header_compile_probe import syntax_check

NAME = "core_get_build_identity_json"
DECL = f"CoreErrorCode {NAME}(char **out_json);"
RETAIN = {"MAX_BATCH_SIZE": "32", "MAX_MODEL_ID_BYTES": "1024", "MAX_TEXT_BYTES": "65536"}
ASSOCIATED = {
    "InferenceParams_MAX_TIMEOUT_MS": ("core-runtime/src/engine/inference_types.rs", "MAX_TIMEOUT_MS", "u64 = i64::MAX as u64 / 1_000_000;"),
    "ModelEncryption_PBKDF2_ITERATIONS": ("core-runtime/src/security/encryption_core.rs", "PBKDF2_ITERATIONS", "u32 = 600_000;"),
}
PREVIOUS_EXCLUSIONS = set("LD LDX ST STX ALU JMP RET MISC W H B DW IMM ABS IND MEM LEN MSH K X JA JEQ JGT JGE JSET KEY_SIZE NONCE_SIZE TAG_SIZE BLOCK_SIZE MIN_SALT_SIZE FORMAT_VERSION".split())
FEATURES = ["gguf", "gguf-cuda", "gguf-metal", "onnx", "ffi", "python", "advanced", "cuda", "metal"]
KEYS = ["name", "version", "commit", "build_date", "rust_version", "features",
        "protocol_version", "target", "cuda_architectures"]
ROOT = Path(__file__).resolve().parents[2]
BASELINE_HASH = "51d2647c7aa8a40e51f066ad30d91ad4f2768267f3ec31267c0c223c1fec18eb"


def baseline():
    b = json.loads(inventory.BASELINE.read_text(encoding="utf-8"))
    if (b["schema"] != inventory.SCHEMA
            or b["snapshot"]["raw_sha256"] != BASELINE_HASH
            or len(b["snapshot"]["declarations"]) != 31
            or len(b["snapshot"]["object_macros"]) != 37):
        raise ValueError("review baseline must be the exact 31/37 snapshot")
    return b["snapshot"]


def removed_macros(original):
    removed = set(original["object_macros"]) - RETAIN.keys()
    if len(removed) != 34 or not ASSOCIATED.keys() <= removed:
        raise ValueError("invalid reviewed removal roster")
    return removed


def check_header(raw):
    """Exact old 31 declarations/layout source + exactly approved 32nd/3 limits."""
    original = baseline()
    snapshot = inventory.snapshot(raw)
    expected = {**original["declarations"], NAME: DECL}
    if snapshot["declarations"] != expected:
        raise ValueError("declaration roster/signature differs from reviewed 31+1")
    if snapshot["object_macros"] != RETAIN:
        raise ValueError("macro roster/value differs from reviewed 3 retained limits")
    # Strip only comments and the one approved new declaration, not old types,
    # enums, preprocessor structure, other signatures or unknown new lines.
    code = inventory.COMMENT.sub(lambda m: "\n" * m.group().count("\n") or " ", raw.decode("utf-8").replace("\r\n", "\n"))
    pattern = re.compile(r"^[ \t]*CoreErrorCode[ \t]+core_get_build_identity_json\(char[ \t]+\*\*out_json\);[ \t]*$", re.M)
    code, count = pattern.subn("", code)
    if count != 1:
        raise ValueError("approved identity declaration not on one exact line")
    old_shape = inventory.snapshot(code.encode("utf-8"))
    if old_shape["nonmacro_source_sha256"] != original["nonmacro_source_sha256"]:
        raise ValueError("existing nonmacro source changed (layout/enums/other)")
    return {"status": "EXPECTED_HEADER_DELTA_MATCH", "header_sha256": snapshot["raw_sha256"],
            "old_declarations_preserved": 31, "declarations": 32,
            "retained_macros": RETAIN, "removed_macro_count": len(removed_macros(original)),
            "generation_proven": False, "abi_qualified": False}


def expected_fixture(old):
    """Derived test fixture only. Never generate or write a deliverable header."""
    original = baseline()
    if inventory.snapshot(old) != original:
        raise ValueError("fixture requires exact old header")
    removed = removed_macros(original)
    text = old.decode("utf-8")
    # Remove only reviewed definitions and their directly preceding full-line
    # comments. The generated header remains the native cbindgen's responsibility.
    for name in sorted(removed):
        pattern = re.compile(r"(?:^//[^\n]*\n)*^#define " + re.escape(name) + r"[^\n]*\n", re.M)
        text, count = pattern.subn("", text)
        if count != 1:
            raise ValueError(f"fixture definition missing or duplicated: {name}")
    anchor = "void core_clear_last_error(void);"
    if text.count(anchor) != 1:
        raise ValueError("fixture anchor missing")
    return text.replace(anchor, anchor + "\n\n" + DECL).encode("utf-8")


def check_source(root=ROOT):
    """Verify source configuration and producer wiring exist, not their execution."""
    original = baseline()
    removed = removed_macros(original)
    config = tomllib.loads((root / "core-runtime/cbindgen.toml").read_text(encoding="utf-8"))
    exclusions = config["export"]["exclude"]
    if len(exclusions) != len(set(exclusions)):
        raise ValueError("duplicate export exclusion")
    if set(exclusions) != PREVIOUS_EXCLUSIONS | (removed - ASSOCIATED.keys()):
        raise ValueError("wrong top-level cbindgen exclusions")
    for path, name, value in ASSOCIATED.values():
        s = (root / path).read_text(encoding="utf-8")
        if f"    /// cbindgen:ignore\n    pub const {name}: {value}" not in s:
            raise ValueError(f"missing associated-constant exclusion or value changed: {name}")
    source = (root / "core-runtime/src/build_identity.rs").read_text(encoding="utf-8")
    cli = (root / "core-runtime/src/version_info.rs").read_text(encoding="utf-8")
    ffi = (root / "core-runtime/src/ffi/build_identity.rs").read_text(encoding="utf-8")
    module = (root / "core-runtime/src/ffi/mod.rs").read_text(encoding="utf-8")
    if re.findall(r'f\.push\("([^"]+)"\)', source) != FEATURES:
        raise ValueError("compiled producer feature roster/order changed")
    fields = re.search(r"struct VersionDocument<'a> \{(.*?)\n\}", source, re.S)
    if not fields or re.findall(r"^    (\w+):", fields.group(1), re.M) != KEYS:
        raise ValueError("producer document keys/order changed")
    if ("serde_json::to_string(&VersionDocument" not in source
            or "gg_core::build_identity::version_json()" not in cli
            or "query_identity(out_json, crate::build_identity::version_json)" not in ffi
            or "pub use build_identity::core_get_build_identity_json;" not in module
            or "#[no_mangle]\npub unsafe extern \"C\" fn core_get_build_identity_json(out_json: *mut *mut c_char) -> CoreErrorCode" not in ffi):
        raise ValueError("shared producer document or C ABI wiring missing")
    if "pub const RUSTC" in source or "pub const CUDA_ARCHITECTURES" in source:
        raise ValueError("new provenance constants must stay private")
    if ("out_json.write(ptr::null_mut())" not in ffi
            or "out_json.write(json.into_raw())" not in ffi
            or ffi.index("out_json.write(ptr::null_mut())") > ffi.index("identity_c_string(produce())")
            or "CoreErrorCode::NullPointer" not in ffi
            or "CoreErrorCode::Internal" not in ffi):
        raise ValueError("C ownership/error source control failed")
    return {"status": "SOURCE_CONTROLS_PASS", "top_level_exclusions": 32,
            "associated_exclusions": 2, "native_runtime_tested": False}


def source_probe(raw, cc, cxx):
    report = check_header(raw)
    original = baseline()
    removed = removed_macros(original)
    with tempfile.TemporaryDirectory(prefix="sdk112-identity-") as temp:
        include = Path(temp)
        (include / "gg_core.h").write_bytes(raw)
        symbols = [*original["declarations"], NAME]
        probe = '#include "gg_core.h"\nvoid exercise(void) {\n' + "".join(
            f"    (void)&{n};\n" for n in symbols
        ) + "}\n"
        probe += "".join(f"#if {name} != {value}\n#error incorrect limit\n#endif\n"
                         for name, value in RETAIN.items())
        for compiler, std, lang in [(cc, "c11", "c"), (cxx, "c++17", "c++")]:
            for text in (probe, (ROOT / "scripts/qualification/sdk112_c_identity_consumer.c").read_text(encoding="utf-8")):
                result = syntax_check(compiler, std, lang, include, text)
                if result.returncode:
                    raise ValueError(f"{lang} syntax probe failed: {result.stderr}")
            # Isolate each previously colliding identifier, and keep the three
            # intended public compatibility exceptions visible.
            for name in sorted(removed | RETAIN.keys()):
                standalone = f"enum {{ {name} = 1 }};\n"
                if syntax_check(compiler, std, lang, include, standalone).returncode:
                    raise ValueError(f"invalid standalone control: {name}")
                result = syntax_check(compiler, std, lang, include, '#include "gg_core.h"\n' + standalone)
                if bool(result.returncode) != (name in RETAIN):
                    raise ValueError(f"unexpected {lang} collision state: {name}")
    return {**report, "c11_syntax": "PASS", "cxx17_syntax": "PASS",
            "removed_namespace_controls_each_language": 34,
            "retained_collision_controls_each_language": 3,
            "native_runtime_tested": False}


def no_duplicate_keys(pairs):
    d = {}
    for key, value in pairs:
        if key in d:
            raise ValueError(f"duplicate identity key: {key}")
        d[key] = value
    return d


def check_document(raw, expected_commit, expected_version, expected_target, expected_features):
    """Require independent source/feature/target pins before native byte comparison."""
    if not re.fullmatch(r"[0-9a-f]{40}", expected_commit):
        raise ValueError("expected commit must be full exact SHA")
    if len(raw) > 8192 or b"\0" in raw:
        raise ValueError("invalid identity document size/NUL")
    d = json.loads(raw.decode("utf-8"), object_pairs_hook=no_duplicate_keys)
    if not isinstance(d, dict) or list(d) != KEYS:
        raise ValueError("wrong identity document shape/order")
    if (d["name"], d["version"], d["commit"], d["target"], d["protocol_version"]) != (
            "GG-CORE", expected_version, expected_commit, expected_target, "V1"):
        raise ValueError("producer identity pin mismatch")
    if expected_features != [f for f in FEATURES if f in expected_features] or d["features"] != expected_features:
        raise ValueError("producer feature pin mismatch")
    if "gguf-cuda" not in expected_features and d["cuda_architectures"] != "not-compiled":
        raise ValueError("non-CUDA build reports CUDA architecture identity")
    if not all(isinstance(d[k], str) for k in KEYS if k != "features"):
        raise ValueError("invalid producer identity types")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", d["build_date"]) or not d["rust_version"]:
        raise ValueError("invalid producer provenance")
    return {"status": "EXPECTED_PRODUCER_PINS_MATCH", "native_runtime_tested": False}


def capture_document(exe, output, expected_commit, expected_version, expected_target, expected_features):
    """Preserve exact stdout bytes from an explicitly selected native CLI."""
    result = subprocess.run([str(exe.resolve(strict=True)), "version", "--json"],
                            capture_output=True, check=True, timeout=30)
    if result.stderr:
        raise ValueError("producer emitted unexpected stderr")
    report = check_document(result.stdout, expected_commit, expected_version,
                            expected_target, expected_features)
    output.write_bytes(result.stdout)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    subs.add_parser("source")
    for name in ("header", "fixture"):
        p = subs.add_parser(name)
        p.add_argument("header", type=Path)
        p.add_argument("--cc", default="gcc")
        p.add_argument("--cxx", default="g++")
    for command in ("identity", "capture"):
        p = subs.add_parser(command)
        if command == "capture":
            p.add_argument("exe", type=Path)
        p.add_argument("document", type=Path)
        p.add_argument("--commit", required=True)
        p.add_argument("--version", required=True)
        p.add_argument("--target", required=True)
        p.add_argument("--features", required=True, help="exact ordered comma-separated feature names")
    args = parser.parse_args()
    try:
        if args.command == "source":
            report = check_source()
        elif args.command in ("header", "fixture"):
            raw = args.header.read_bytes()
            if args.command == "fixture":
                raw = expected_fixture(raw)
            report = source_probe(raw, args.cc, args.cxx)
            report["input_kind"] = "DERIVED_TEST_FIXTURE" if args.command == "fixture" else "SUPPLIED_HEADER"
        else:
            pins = (args.commit, args.version, args.target,
                    args.features.split(",") if args.features else [])
            if args.command == "capture":
                report = capture_document(args.exe, args.document, *pins)
            else:
                report = check_document(args.document.read_bytes(), *pins)
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as ex:
        print(f"identity gate refused: {ex}", file=sys.stderr)
        return 1
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
