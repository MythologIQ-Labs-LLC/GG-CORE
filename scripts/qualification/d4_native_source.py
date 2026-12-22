"""Offline D4 content check. Run python d4_native_source.py METADATA.json before build.

Use fresh cargo metadata --locked --offline --all-features --format-version 1
from the actual build environment. Checks paths and raw bytes, independent of
OS executable bits. Does not certify linkage, origin, or source admission.
"""
import hashlib
import json
from pathlib import Path
import stat
import sys

from test_d4_source_identity import check_graph, NATIVE

PIN = "5cf699aa7fd3882aa8edb10638804fa8ed165dee94898f29c31335fb1cb40a6e"


def inventory(root):
    """Digest sorted UTF-8 relative paths, NUL and fixed-size SHA256 bytes."""
    files = []
    pending = [root]
    while pending:
        folder = pending.pop()
        check_kind(folder, True)
        for path in folder.iterdir():
            if folder == root and path.name == ".git":
                continue
            is_dir = check_kind(path)
            # Cargo may leave a zero-byte completion marker at the checkout root.
            if folder == root and path.name == ".cargo-ok":
                if is_dir or path.lstat().st_size != 0:
                    raise ValueError("invalid Cargo completion marker")
                continue
            if is_dir:
                pending.append(path)
            else:
                files.append(path.relative_to(root).as_posix().encode("utf-8"))
    result = hashlib.sha256()
    for name in sorted(files):
        with (root / name.decode("utf-8")).open("rb") as stream:
            result.update(name + b"\0" + hashlib.file_digest(stream, "sha256").digest())
    return len(files), result.hexdigest()


def check_kind(path, directory=False):
    info = path.lstat()
    if getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("unexpected reparse point")
    if stat.S_ISDIR(info.st_mode):
        return True
    if directory or not stat.S_ISREG(info.st_mode):
        raise ValueError("unexpected source entry")
    return False


def verify(packages):
    check_graph(packages)
    pkg = next(p for p in packages if p["name"] == "llama-cpp-sys-2")
    manifest = Path(pkg["manifest_path"])
    if not manifest.is_absolute() or manifest.name != "Cargo.toml" or not manifest.is_file():
        raise ValueError("missing sys manifest")
    count, digest = inventory(manifest.parent / "llama.cpp")
    if (count, digest) != (4895, PIN):
        raise ValueError("native source inventory mismatch")
    return dict(native=NATIVE, files=count, inventory_sha256=digest, scope="content-only")


if __name__ == "__main__":
    try:
        data = json.loads(Path(sys.argv[1]).read_bytes())
        print(json.dumps(verify(data["packages"])))
    except (IndexError, OSError, ValueError, TypeError, KeyError, AttributeError):
        sys.exit("D4 native source verification failed. Check metadata and staged source.")
