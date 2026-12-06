"""Verify Windows app-local runtime custody before installed acceptance."""
import hashlib
import json
import re
from pathlib import Path


class RuntimePinError(ValueError):
    pass


REQUIRED = {"gg-core-cli.exe", "msvcp140.dll", "vcomp140.dll",
            "vcruntime140.dll", "vcruntime140_1.dll"}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_runtime(binary, manifest, expected_sha, source_commit):
    """Check trusted manifest bytes and exact executable/DLL sibling inventory."""
    binary, manifest = Path(binary), Path(manifest)
    if not isinstance(expected_sha, str) or not re.fullmatch(r"[0-9a-f]{64}", expected_sha):
        raise RuntimePinError("invalid-manifest-pin")
    if not isinstance(source_commit, str) or not re.fullmatch(r"[0-9a-f]{40}", source_commit):
        raise RuntimePinError("invalid-source-pin")
    raw = manifest.read_bytes()
    if hashlib.sha256(raw).hexdigest() != expected_sha:
        raise RuntimePinError("manifest-pin-mismatch")
    doc = json.loads(raw)
    if (not isinstance(doc, dict) or doc.get("schema") != "gg-core-offline-package/v1"
            or doc.get("name") != "GG-CORE" or doc.get("target") != "windows-x86_64"
            or doc.get("commit") != source_commit or not isinstance(doc.get("files"), list)):
        raise RuntimePinError("package-identity-mismatch")
    entries = {}
    for item in doc["files"]:
        if not isinstance(item, dict) or not isinstance(item.get("path"), str):
            raise RuntimePinError("invalid-manifest-entry")
        name = item["path"]
        key = name.casefold()
        if key != "gg-core-cli.exe" and not key.endswith(".dll"):
            continue
        sha, size = item.get("sha256"), item.get("size")
        if (not re.fullmatch(r"[A-Za-z0-9._-]+", name) or key in entries
                or not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{64}", sha)
                or type(size) is not int or size <= 0):
            raise RuntimePinError("invalid-runtime-entry")
        entries[key] = (name, sha, size)
    if not REQUIRED <= entries.keys() or binary.name.casefold() != "gg-core-cli.exe":
        raise RuntimePinError("missing-required-runtime")
    actual = {}
    for child in binary.parent.iterdir():
        key = child.name.casefold()
        if key != "gg-core-cli.exe" and not key.endswith(".dll"):
            continue
        if key in actual or child.is_symlink() or not child.is_file():
            raise RuntimePinError("invalid-staged-runtime")
        actual[key] = child
    if actual.keys() != entries.keys():
        raise RuntimePinError("runtime-inventory-mismatch")
    result = []
    for key, (_, sha, size) in sorted(entries.items()):
        child = actual[key]
        if child.stat().st_size != size or digest(child) != sha:
            raise RuntimePinError("runtime-content-mismatch")
        result.append({"path": key, "sha256": sha, "size": size})
    return {"manifest_sha256": expected_sha, "producer": source_commit,
            "runtime_files": result}


def add_runtime_args(parser):
    parser.add_argument("--installed-manifest", type=Path)
    parser.add_argument("--installed-manifest-sha256")


def runtime_receipt(args, binary, source_commit):
    if args.installed_manifest is None and args.installed_manifest_sha256 is None:
        return {"custody": "unqualified-diagnostic"}
    if args.installed_manifest is None or args.installed_manifest_sha256 is None:
        raise RuntimePinError("incomplete-package-pin")
    result = verify_runtime(binary, args.installed_manifest,
                            args.installed_manifest_sha256, source_commit)
    return {"custody": "pinned-installed-package", **result}
