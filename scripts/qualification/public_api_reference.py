"""Read-only, source-defined API inventory for #112; not an ABI or conformance gate."""

import argparse
import ast
import difflib
import hashlib
from pathlib import Path
import re
import sys
import tomllib

SOURCE = "da911d97a6a772faa5c22ac6dbb635d27ff9e7ea"
REFERENCE = "docs/integration/PUBLIC_API_SOURCE_REFERENCE.md"
QUALIFIED_C_SOURCE = "50a4c97f69ee1f63562789b2c7e8698847f0a5f8"
TYPED_LIMITS = {"MAX_TEXT_BYTES": "65536", "MAX_BATCH_SIZE": "32", "MAX_MODEL_ID_BYTES": "1024"}
IDENTITY_DECL = "CoreErrorCode core_get_build_identity_json(char **out_json);"
PATHS = (
    "core-runtime/Cargo.toml",
    "core-runtime/cbindgen.toml",
    "core-runtime/include/gg_core.h",
    "core-runtime/src/lib.rs",
    "core-runtime/src/runtime_facade.rs",
    "core-runtime/src/build_identity.rs",
    "core-runtime/src/version_info.rs",
    "core-runtime/src/ffi/mod.rs",
    "core-runtime/src/ffi/build_identity.rs",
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
    code = re.sub(r"/\*.*?\*/|//[^\n]*", lambda m: "\n" * m.group().count("\n") or " ",
                  header, flags=re.S)
    if re.search(r"\\\s*\n", code):
        raise ValueError("C header line continuations require review")
    functions = re.findall(r"^([^\n;{}#]+?\b(core_\w+)\s*\([^;{}#]*\));", code, re.M)
    unique([name for _, name in functions], "C function names")
    all_names = re.findall(r"\b(core_\w+)\s*\(", code)
    if len(all_names) != len(functions) or set(all_names) != {name for _, name in functions}:
        raise ValueError("unrecognized or duplicate C function declaration")
    macros = {}
    for name, value in re.findall(r"^[ \t]*#[ \t]*define[ \t]+(\w+)([^\n]*)$", code, re.M):
        if name in macros or value.startswith("("):
            raise ValueError(f"duplicate or function-like C macro: {name}")
        macros[name] = " ".join(value.split())
    if macros.pop("GG_CORE_H", None) != "":
        raise ValueError("missing or changed C header guard")
    return [" ".join(decl.split()) + ";" for decl, _ in functions], list(macros.items())


def validate_approved_c_surface(declarations, macros, ffi_module, ffi_identity):
    if len(declarations) != 32 or IDENTITY_DECL not in declarations:
        raise ValueError("owner-approved 31+1 C identity contract drift")
    if len(macros) != len(TYPED_LIMITS) or dict(macros) != TYPED_LIMITS:
        raise ValueError("owner-approved typed C limit and namespace contract drift")
    if ("pub use build_identity::core_get_build_identity_json;" not in ffi_module
            or '#[no_mangle]\npub unsafe extern "C" fn core_get_build_identity_json' not in ffi_identity):
        raise ValueError("C producer identity registration drift")


def validate_async_context(stub):
    classes = {node.name: node for node in ast.parse(stub).body if isinstance(node, ast.ClassDef)}
    for cls, name, expected in (
        ("Runtime", "session_async", "AsyncSession"),
        ("AsyncSession", "__aenter__", "Awaitable[AsyncSession]"),
        ("AsyncSession", "__aexit__", "Awaitable[bool]"),
    ):
        methods = [node for node in classes[cls].body
                   if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == name]
        if (len(methods) != 1 or not isinstance(methods[0], ast.FunctionDef)
                or methods[0].returns is None or ast.unparse(methods[0].returns) != expected):
            raise ValueError("async context-manager stub contract drift")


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
    validate_approved_c_surface(decl, macros, source["core-runtime/src/ffi/mod.rs"],
                                source["core-runtime/src/ffi/build_identity.rs"])
    validate_async_context(source["core-runtime/python/gg_core/_core.pyi"])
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
        f"The retained header exposes {len(macros)} value macros, the owner-approved typed limits: "
        + ", ".join(f"`{name}={value}`" for name, value in macros) + ". The 34 internal macros "
        "were intentionally excluded rather than promised as public API. This pre-v1 source migration "
        "does not remove an exported binary function; the historical header is a test fixture only. "
        "The 31 previous declarations and type-layout source fingerprint are checked separately by "
        "`sdk112_c_identity_gate.py`. The additive model-free `core_get_build_identity_json` returns "
        "an owned UTF-8 JSON C string on success and clears a valid output slot on error. Free the "
        "returned string with the same loaded producer's `core_free_string`. Free other owned objects "
        "with their corresponding release functions; the writable output slot must not hold a live "
        "allocation requiring release. Check error codes and thread-local last error.",
        f"Native Windows C-only development verification was recorded at exact producer "
        f"[`{QUALIFIED_C_SOURCE}`](https://github.com/MythologIQ-Labs-LLC/GG-CORE/commit/{QUALIFIED_C_SOURCE}) "
        "([run 52383324132](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/52383324132)); "
        "the retained header bytes derive from that run. The retained-source anchor above is a "
        "different commit, not an independently qualified producer or approved release. The historical "
        "consumer was rebuilt, not a previously distributed executable. See "
        "[SDK112_C_IDENTITY_CONSOLIDATED.md](SDK112_C_IDENTITY_CONSOLIDATED.md).",
        f"## Python package ({len(names)} exported names)\n\nPackage `gg_core`; "
        "native module `gg_core._core` (feature `python`). These are source stub signatures, "
        "not verified runtime behavior. Native-only registered names: " +
        ", ".join(f"`{n}`" for n in internal) + ".",
        "```python\n" + "\n".join(py) + "\n```",
        "The source async context contract now declares `Runtime.session_async()` as a synchronous "
        "factory and returns awaitables from `AsyncSession.__aenter__`/`__aexit__`. The native source "
        "uses the running event loop's future and exit does not suppress exceptions. The separate "
        "Windows native Python wheel at `00e08443d1072a91259a7400977f729311e8f329` passed the "
        "five async-context installed tests; that evidence does not qualify this retained-source "
        "anchor. Lifecycle refusals and runtime/stub parity still require exact installed consumer "
        "acceptance.",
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
        "Remaining: detailed supported-surface and compatibility/deprecation disposition within "
        "owner-approved OD-9, exact installed CLI/IPC/Rust/C/Python conformance, genuine previous "
        "installed consumer/application-state migration, upgrade/rollback and independent acceptance. "
        "See the existing December 23 owner-approved Windows 11 x64 CPU/CUDA v1 scope in "
        "[V1_MILESTONE_GATES.md](../release/V1_MILESTONE_GATES.md); deferred platform evidence "
        "remains in the complete matrix. No additional platform or compatibility gate is waived.",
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
