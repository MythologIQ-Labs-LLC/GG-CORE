"""Model-free custody check for a Windows x64 C SDK portable archive.

Checks the same three files staged from the build, and the short import
records of the MSVC COFF import library against the generated header.
This is not a native linker test, DLL/export validation or ABI qualification.
"""
import argparse
import hashlib
import re
import stat
import struct
import sys
import tarfile
from pathlib import Path

SDK_FILES = ("gg_core.dll", "gg_core.dll.lib", "gg_core.h")
AR_MAGIC = b"!<arch>\n"
IMPORT_MAGIC = b"\0\0\xff\xff"
AMD64 = 0x8664
MAX_METADATA = 16 * 1024 * 1024


def regular_nonempty(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_size == 0:
        raise ValueError(f"not a nonempty regular SDK file: {path}")
    return info.st_size


def metadata(path):
    if regular_nonempty(path) > MAX_METADATA:
        raise ValueError(f"SDK metadata too large: {path}")
    return path.read_bytes()


def header_symbols(header):
    text = header.decode("utf-8")
    text = re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.DOTALL)
    symbols = re.findall(r"\b(core_[A-Za-z0-9_]+)\s*\(", text)
    if not symbols or len(symbols) != len(set(symbols)):
        raise ValueError("header has no unique core_* function declarations")
    return set(symbols)


def import_symbols(library):
    if not library.startswith(AR_MAGIC):
        raise ValueError("not a COFF archive")
    symbols = set()
    pos = len(AR_MAGIC)
    while pos < len(library):
        header = library[pos:pos + 60]
        if len(header) != 60 or header[58:] != b"`\n":
            raise ValueError("malformed COFF archive header")
        size_field = header[48:58].strip()
        if not size_field.isdigit():
            raise ValueError("invalid COFF archive member size")
        size = int(size_field)
        start = pos + 60
        end = start + size
        if end > len(library) or (size % 2 and library[end:end + 1] != b"\n"):
            raise ValueError("truncated COFF archive member or padding")
        pos = end + size % 2
        name = header[:16].rstrip()
        # Linker symbol tables and long-name table are not import objects.
        if name in (b"/", b"//"):
            continue
        member = library[start:end]
        if not member.startswith(IMPORT_MAGIC):
            continue
        if len(member) < 20:
            raise ValueError("truncated short import header")
        _, _, version, machine, _, data_size, _, flags = struct.unpack_from("<HHHHIIHH", member)
        if version != 0 or machine != AMD64 or data_size != len(member) - 20:
            raise ValueError("short import record is not a valid x64 COFF import")
        # Named imports can also have a third export-as string; the public
        # x64 C functions use undecorated named code imports.
        fields = member[20:].split(b"\0")
        if len(fields) < 3 or not fields[0] or fields[-1] != b"":
            raise ValueError("malformed short import strings")
        if fields[1].lower() != b"gg_core.dll":
            raise ValueError("short import refers to the wrong DLL")
        symbol = fields[0].decode("ascii")
        if symbol.startswith("core_"):
            if flags != 4 or len(fields) != 3:  # IMPORT_CODE | (IMPORT_NAME << 2)
                raise ValueError(f"invalid named x64 code import: {symbol}")
            if symbol in symbols:
                raise ValueError(f"duplicate short import: {symbol}")
            symbols.add(symbol)
    return symbols


def digest(stream):
    result = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        result.update(chunk)
    return result.hexdigest()


def audit(archive, stage):
    expected = {}
    for name in SDK_FILES:
        path = stage / name
        size = regular_nonempty(path)
        with path.open("rb") as stream:
            expected[f"{stage.name}/{name}"] = (size, digest(stream))
    required = header_symbols(metadata(stage / "gg_core.h"))
    actual = import_symbols(metadata(stage / "gg_core.dll.lib"))
    if actual != required:
        raise ValueError(
            f"C import/header mismatch: missing={sorted(required - actual)}, "
            f"unexpected={sorted(actual - required)}"
        )
    seen = set()
    # Never extract input paths or execute binaries. Compare streamed archive
    # member bytes directly to the same staged files before upload.
    with tarfile.open(archive, "r|gz") as bundle:
        for member in bundle:
            # Reject aliases or duplicates of the SDK names on a
            # case-insensitive Windows filesystem, even when nested.
            path = member.name.replace("\\", "/")
            leaf = path.rsplit("/", 1)[-1].rstrip(". ").casefold()
            if leaf not in SDK_FILES:
                continue
            if member.name not in expected or member.name in seen:
                raise ValueError(f"unexpected/duplicate SDK archive path: {member.name}")
            if not member.isfile() or member.size != expected[member.name][0]:
                raise ValueError(f"invalid SDK archive member: {member.name}")
            with bundle.extractfile(member) as stream:
                if digest(stream) != expected[member.name][1]:
                    raise ValueError(f"SDK archive digest mismatch: {member.name}")
            seen.add(member.name)
    if seen != set(expected):
        raise ValueError(f"missing SDK archive members: {sorted(set(expected) - seen)}")
    return len(required)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("stage", type=Path)
    args = parser.parse_args()
    try:
        count = audit(args.archive, args.stage)
    except (OSError, ValueError, tarfile.TarError, EOFError) as error:
        print(f"Windows C SDK archive refused: {error}", file=sys.stderr)
        return 1
    print(f"Windows C SDK custody: 3 exact staged files; {count} named C imports")
    return 0


if __name__ == "__main__":
    sys.exit(main())
