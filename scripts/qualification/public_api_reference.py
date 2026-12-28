"""Read-only, source-defined API inventory for #112; not an ABI or conformance gate."""

import argparse
import ast
import difflib
import hashlib
from pathlib import Path
import re
import sys
import tomllib

SOURCE = "b1ee216a06036a0fbc00caa3504457b684e58765"
REFERENCE = "docs/integration/PUBLIC_API_SOURCE_REFERENCE.md"
PATHS = (
    "core-runtime/Cargo.toml",
    "core-runtime/include/gg_core.h",
    "core-runtime/src/lib.rs",
    "core-runtime/src/runtime_facade.rs",
    "core-runtime/src/build_identity.rs",
    "core-runtime/src/ffi/mod.rs",
    "core-runtime/src/ffi/types.rs",
    "core-runtime/src/python/mod.rs",
    "core-runtime/src/python/runtime.rs",
    "core-runtime/src/python/session.rs",
    "core-runtime/src/python/streaming.rs",
    "core-runtime/python/gg_core/_core.pyi",
    "core-runtime/python/gg_core/__init__.py",
    "core-runtime/python/pyproject.toml",
    "core-runtime/src/cli/status.rs",
    "core-runtime/src/ipc/mod.rs",
    "core-runtime/src/ipc/protocol.rs",
    "core-runtime/src/ipc/protocol_types.rs",
    "core-runtime/src/ipc/protocol_compat.rs",
    "core-runtime/src/ipc/protocol_codec.rs",
    "core-runtime/src/ipc/protocol_typed.rs",
    "core-runtime/src/ipc/protocol_structured.rs",
    "core-runtime/src/ipc/protocol_capability_types.rs",
    "core-runtime/src/ipc/protocol_model_types.rs",
    "core-runtime/src/ipc/protocol_usage_types.rs",
    "core-runtime/src/ipc/protocol_release_types.rs",
    "core-runtime/src/ipc/protocol_switch_types.rs",
    "core-runtime/src/ipc/protocol_selection_types.rs",
    "core-runtime/src/ipc/protocol_adaptive_types.rs",
)


def unique(items, label):
    if not items or len(set(items)) != len(items):
        raise ValueError(f"empty or duplicate {label}")
    return items


def c_surface(header):
    code = re.sub(r"/\*.*?\*/|//[^\n]*", "", header, flags=re.S)
    functions = re.findall(r"^([^\n;{}#]+?\b(core_\w+)\([^;{}]*\));", code, re.M)
    unique([name for _, name in functions], "C function names")
    macros = re.findall(r"^#define (\w+) +(.+)$", code, re.M)
    return [" ".join(decl.split()) + ";" for decl, _ in functions], macros


def python_surface(init, stub, native):
    package, types = ast.parse(init), ast.parse(stub)
    exports = [
        ast.literal_eval(n.value) for n in package.body
        if isinstance(n, ast.Assign)
        and any(isinstance(t, ast.Name) and t.id == "__all__" for t in n.targets)
    ]
    if len(exports) != 1 or not isinstance(exports[0], list):
        raise ValueError("expected one literal package __all__ list")
    names = exports[0]
    if any(not isinstance(n, str) or not n.isidentifier() for n in names):
        raise ValueError("invalid export name")
    unique(names, "Python exports")
    imports = [
        a.name for n in package.body if isinstance(n, ast.ImportFrom)
        and n.module == "_core" and n.level == 1
        for a in n.names if a.asname is None
    ]
    classes = {n.name: n for n in types.body if isinstance(n, ast.ClassDef)}
    native_names = re.findall(r"add_class::<\w+::(\w+)>\(\)", native)
    native_names += re.findall(r'm\.add\(\s*"([^"]+)"', native)
    version_stub = any(isinstance(n, ast.AnnAssign) and isinstance(n.target, ast.Name)
                       and n.target.id == "__version__" for n in types.body)
    covered = set(classes) | ({"__version__"} if version_stub else set())
    if set(names) != set(imports) or not set(names) <= covered or not set(names) <= set(native_names):
        raise ValueError("package export, type stub, or native registration mismatch")
    signatures = []
    for name in names:
        if name == "__version__":
            signatures.append("__version__: str")
            continue
        cls = classes[name]
        bases = ", ".join(ast.unparse(b) for b in cls.bases)
        signatures.append(f"class {name}" + (f"({bases})" if bases else "") + ":")
        members = []
        for n in cls.body:
            if isinstance(n, ast.AnnAssign):
                members.append(ast.unparse(n))
            elif isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)):
                members.extend("@" + ast.unparse(d) for d in n.decorator_list)
                prefix = "async " if isinstance(n, ast.AsyncFunctionDef) else ""
                ret = " -> " + ast.unparse(n.returns) if n.returns else ""
                members.append(f"{prefix}def {n.name}({ast.unparse(n.args)}){ret}: ...")
        signatures.extend("    " + item for item in members or ["..."])
    return names, signatures, sorted(set(native_names) - set(names))


def ipc_surface(source):
    body = source.split("pub enum IpcMessage {", 1)
    if len(body) != 2 or not re.search(
        r'#\[serde\(tag = "type"\)\]\s*#\[non_exhaustive\]\s*$',
        body[0],
    ):
        raise ValueError("missing expected IpcMessage declaration attributes")
    tags = re.findall(r'^    #\[serde\(rename = "([a-z_]+)"\)\]\s*\n    (\w+)', body[1], re.M)
    unique([tag for tag, _ in tags], "IPC tags")
    unique([variant for _, variant in tags], "IPC variants")
    return tags


def render(root):
    source = {}
    hashes = []
    for path in PATHS:
        raw = (root / path).read_bytes()
        source[path] = raw.decode("utf-8")
        hashes.append(f"| `{path}` | `{hashlib.sha256(raw).hexdigest()}` |")
    h = source["core-runtime/include/gg_core.h"]
    decl, macros = c_surface(h)
    names, py, internal = python_surface(source["core-runtime/python/gg_core/__init__.py"],
                                         source["core-runtime/python/gg_core/_core.pyi"],
                                         source["core-runtime/src/python/mod.rs"])
    ipc = ipc_surface(source["core-runtime/src/ipc/protocol_types.rs"])
    lib = source["core-runtime/src/lib.rs"]
    facade = source["core-runtime/src/runtime_facade.rs"]
    modules = unique(re.findall(r"^pub mod (\w+);", lib, re.M), "Rust modules")
    methods = re.findall(r"^    (pub (?:async )?fn (?:new|infer|infer_stream)\([^{}]+?)\s*\{",
                         lib + "\n" + facade, re.M)
    if len(methods) != 3:
        raise ValueError("expected three documented Rust facade entry points")
    status = source["core-runtime/src/cli/status.rs"]
    quantiles = re.findall(r"^    pub (p(?:50|95|99)_latency_ms): (.*),$", status, re.M)
    if len(quantiles) != 3 or any(ty != "Option<f64>" for _, ty in quantiles):
        raise ValueError("owner-approved nullable quantile contract drift")
    cargo = tomllib.loads(source["core-runtime/Cargo.toml"])
    version = cargo["package"]["version"]
    features = cargo["features"]
    sections = [
        "# GG-CORE public API source reference (review draft)",
        f"Source: [`{SOURCE}`](https://github.com/MythologIQ-Labs-LLC/GG-CORE/tree/{SOURCE}).",
        "**Source inventory only; not an approved supported API, a binary ABI check, installed "
        f"qualification, or release authorization.** The crate version is `{version}` at this "
        "source. Confirm exact installed artifact and feature support independently.",
        "Declared Cargo feature names: " + ", ".join(f"`{name}`" for name in features) +
        ". Feature declaration is not evidence of a compiled, installed or usable backend.",
        "## Embedded Rust\n\nUse the secure Runtime facade, not direct inference-engine access. "
        "The following source entry points are observed; `infer_stream` requires `gguf`. "
        "Build identity is exposed separately in `build_identity.rs`.",
        "```rust\n" + "\n".join(" ".join(x.split()) for x in methods) + "\n```",
        "Public root modules (visibility is NOT owner-approved stability): " +
        ", ".join(f"`{m}`" for m in modules) + ". Types, transitive methods and "
        "feature-gated visibility must be reviewed separately.",
        f"## C header ({len(decl)} function declarations)\n\nRequires `ffi`. Use the matching "
        "installed header and binary. These are header declarations, not verified exported "
        "symbols, ordinals, struct layout or calling convention.",
        "```c\n" + "\n".join(decl) + "\n```",
        f"The header exposes {len(macros)} value macros; incidental constants are **not** "
        "approved as stable public API. Their exact bytes and all type definitions remain in "
        "the pinned header. Free result/string/session/runtime objects using the corresponding "
        "declared release functions; check error codes and thread-local last error.",
        f"## Python package ({len(names)} exported names)\n\nPackage `gg_core`; "
        "native module `gg_core._core` (feature `python`). These are source stub signatures, "
        "not verified runtime behavior. Native-only registered names: " +
        ", ".join(f"`{n}`" for n in internal) + ".",
        "```python\n" + "\n".join(py) + "\n```",
        "**Known gap:** the current AsyncSession context-manager Rust methods return directly, "
        "not awaitables. Do not claim async context-manager compatibility. Lifecycle refusals "
        "and runtime/stub parity still require native external-consumer acceptance.",
        f"## Local IPC ({len(ipc)} explicit frame tags)\n\nProtocol types declare current/minimum "
        "V1 and support V1/V2 negotiation. The transport codec is JSON; no HTTP listener. "
        "Authenticate for protected operations and discover optional capabilities on that connection; compiled features "
        "do not prove installed model or device readiness. "
        "The per-operation permission matrix still requires separate acceptance. Use the exact payload definitions in the pinned protocol files below, rather than "
        "assuming all frames share the historical IPC schema page.",
        "| Wire tag | Rust variant |\n| --- | --- |\n" +
        "\n".join(f"| `{tag}` | `{variant}` |" for tag, variant in ipc),
        "The owner approved non-exhaustive Rust IpcMessage and nullable latency quantiles "
        "in #112. Consumers must include wildcard Rust matches; unknown latency is JSON null "
        "or human N/A, not zero. Quantile types: " +
        ", ".join(f"`{n}: {t}`" for n, t in quantiles) + ".",
        "## Exact reviewed input files\n\nSHA-256 of original bytes; even comment-only edits "
        "require review. This is a scoped inventory, not all transitive Rust API, implementation "
        "sources, generated ABI or runtime behavior. No change is approved merely because "
        "a refreshed reference matches.",
        "| Path | SHA-256 |\n| --- | --- |\n" + "\n".join(hashes),
        "## Verify\n\nFrom repository root with Python 3.12 (reference generator version): "
        "`python scripts/qualification/public_api_reference.py --check`. "
        "For a candidate diff, run `--render` (stdout only); inspect differences, do not "
        "overwrite this reference automatically. Deliberate baseline refresh requires a new "
        "source anchor, review and disposition under #112. This checker never grants release GO.",
        "Remaining: owner-supported surface decision, explicit compatibility/deprecation "
        "policy, exact installed Rust/C/Python/IPC conformance, upgrade/rollback and independent "
        "acceptance. No platform or compatibility gate is waived.",
    ]
    return "\n\n".join(sections) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--render", action="store_true")
    group.add_argument("--check", action="store_true")
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    args = parser.parse_args()
    try:
        actual = render(args.root)
        if args.render:
            print(actual, end="")
            return 0
        expected = (args.root / REFERENCE).read_bytes().decode("utf-8")
        if actual != expected:
            sys.stderr.writelines(difflib.unified_diff(expected.splitlines(True), actual.splitlines(True),
                                                       fromfile="reviewed", tofile="current"))
            return 1
        print("SOURCE_REFERENCE_MATCH (not installed conformance or release approval)")
        return 0
    except (OSError, UnicodeError, ValueError, SyntaxError, KeyError, TypeError) as exc:
        print(f"SOURCE_REFERENCE_INVALID: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
