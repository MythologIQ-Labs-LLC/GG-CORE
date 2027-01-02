"""Read-only, exact-wheel custody for an isolated installed gg_core consumer."""
import hashlib
import importlib.machinery
from pathlib import Path, PurePosixPath
import re
import stat
import zipfile

SHA = re.compile(r"[0-9a-f]{64}\Z")
ROOTS = {"gg_core", "gg_core.libs"}
MAX_BYTES = 512 * 1024 * 1024
MAX_FILES = 512


class CustodyError(Exception):
    """Stable, non-sensitive custody refusal."""


def digest_stream(stream, limit=MAX_BYTES):
    h = hashlib.sha256()
    size = 0
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        size += len(chunk)
        if size > limit:
            raise CustodyError("wheel-file-too-large")
        h.update(chunk)
    return h.hexdigest()


def regular_file(path):
    path = Path(path).absolute()
    if (path.resolve(strict=True) != path
            or not stat.S_ISREG(path.lstat().st_mode)):
        raise CustodyError("wheel-nonregular-or-aliased-file")
    return path


def file_digest(path):
    with regular_file(path).open("rb") as stream:
        return digest_stream(stream)


def entry_name(name):
    parts = name.split("/")
    if ("\\" in name or ":" in name or any(
            not p or p in {".", ".."} or p.endswith((".", " "))
            for p in parts)):
        raise CustodyError("wheel-noncanonical-entry")
    # Refuse device aliases and Windows ADS, even on POSIX.
    if any(re.fullmatch(r"(?i)(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])", p.split(".")[0])
           for p in parts):
        raise CustodyError("wheel-noncanonical-entry")
    return parts


def wheel_inventory(wheel, sha256):
    wheel = regular_file(wheel)
    if not isinstance(sha256, str) or SHA.fullmatch(sha256) is None or file_digest(wheel) != sha256:
        raise CustodyError("wheel-sha-mismatch")
    found = {}
    seen = set()
    metadata_roots = set()
    with zipfile.ZipFile(wheel) as archive:
        entries = archive.infolist()
        if not 1 <= len(entries) <= MAX_FILES or sum(i.file_size for i in entries) > MAX_BYTES:
            raise CustodyError("wheel-inventory-bound")
        for info in entries:
            name = info.filename
            # Wheels are file archives; explicit directory entries may be skipped
            # only after validating their names and type.
            name = name[:-1] if info.is_dir() else name
            parts = entry_name(name)
            key = name.casefold()
            mode = (info.external_attr >> 16) & 0xFFFF
            if key in seen or stat.S_IFMT(mode) not in {0, stat.S_IFDIR if info.is_dir() else stat.S_IFREG}:
                raise CustodyError("wheel-duplicate-or-special-entry")
            seen.add(key)
            root = parts[0]
            if root.endswith(".dist-info"):
                metadata_roots.add(root)
                continue
            if root not in ROOTS:
                raise CustodyError("wheel-unsupported-layout")
            if info.is_dir():
                continue
            if len(parts) < 2 or "__pycache__" in parts or name.lower().endswith((".pyc", ".pyo")):
                raise CustodyError("wheel-unexpected-code-layout")
            with archive.open(info) as stream:
                found[name] = digest_stream(stream)
    if len(metadata_roots) != 1 or "gg_core/__init__.py" not in found:
        raise CustodyError("wheel-package-layout")
    extensions = [name for name in found if str(PurePosixPath(name).parent) == "gg_core"
                  and PurePosixPath(name).name.startswith("_core.")
                  and any(PurePosixPath(name).name == "_core" + suffix
                          for suffix in importlib.machinery.EXTENSION_SUFFIXES)]
    if len(extensions) != 1:
        raise CustodyError("wheel-native-extension-layout")
    return found, extensions[0]


def installed_inventory(platlib, expected):
    platlib = Path(platlib).absolute()
    if platlib.resolve(strict=True) != platlib or not platlib.is_dir():
        raise CustodyError("wheel-installed-root")
    actual = {}
    for root in ROOTS:
        directory = platlib / root
        if not directory.exists() and not directory.is_symlink():
            continue
        # Traverse only real directories, never follow links/reparse aliases.
        stack = [directory]
        nodes = 0
        while stack:
            path = stack.pop()
            nodes += 1
            if nodes > MAX_FILES * 2 or path.resolve(strict=True) != path:
                raise CustodyError("wheel-installed-layout")
            mode = path.lstat().st_mode
            if stat.S_ISDIR(mode):
                stack.extend(path.iterdir())
            elif stat.S_ISREG(mode) and path != directory:
                name = path.relative_to(platlib).as_posix()
                if name not in expected:
                    raise CustodyError("wheel-installed-inventory-mismatch")
                actual[name] = file_digest(path)
            else:
                raise CustodyError("wheel-installed-layout")
    if actual != expected:
        raise CustodyError("wheel-installed-inventory-mismatch")
    return actual


def verify_wheel(wheel, sha256, platlib):
    expected, extension = wheel_inventory(wheel, sha256)
    installed_inventory(platlib, expected)
    return {"wheel_sha256": sha256, "package_file_count": len(expected),
            "native_module_sha256": expected[extension],
            "package_inventory_sha256": hashlib.sha256(
                "".join(f"{name}\0{expected[name]}\n" for name in sorted(expected)).encode("utf-8")
            ).hexdigest()}, extension
