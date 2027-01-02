"""Bounded ordinary-file reads for the #321 research evidence boundary.

POSIX: one no-follow directory descriptor anchors a snapshot; child reads
are descriptor-relative and nonblocking. Platforms without these primitives
(including Windows): per-component lstat + before/open/after identity checks,
not a race-free directory-handle containment claim. The operator must own
the evidence parent and enforce ACLs. This is not a general sandbox.
"""
import os
from pathlib import Path, PureWindowsPath
import stat


def require(condition, message):
    if not condition:
        raise ValueError(message)


def ordinary(info, directory=False):
    mode_ok = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)
    reparse = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
    return (mode_ok and not getattr(info, "st_file_attributes", 0) & reparse
            and (directory or info.st_nlink == 1) and info.st_ino != 0)


def identity(info):
    return info.st_dev, info.st_ino


def fingerprint(info):
    return identity(info), info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_nlink


def absolute(path):
    path = Path(path)
    require(".." not in path.parts, "parent traversal not permitted")
    # Path.absolute() does not resolve links; they must be refused, not followed.
    if os.name == "nt":
        require(not (path.drive or path.root) or path.is_absolute(), "ambiguous Windows evidence path")
    path = path.absolute()
    require(path.is_absolute(), "absolute evidence path required")
    if os.name == "nt":
        # No UNC shares, device namespaces or drive-relative aliases.
        anchor = path.anchor
        require(len(anchor) == 3 and anchor[0] in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
                and anchor[1:] == ":\\", "local Windows drive required")
    for component in path.parts[1:]:
        basename(component)
    return path


def basename(name):
    require(type(name) is str and bool(name) and name not in (".", "..")
            and all(x not in name for x in ("/", "\\", "\x00", ":"))
            and not name.endswith((" ", ".")) and not PureWindowsPath(name).is_reserved(),
            "invalid evidence basename")


def anchored_available():
    return (hasattr(os, "O_DIRECTORY") and hasattr(os, "O_NOFOLLOW")
            and os.open in os.supports_dir_fd and os.stat in os.supports_dir_fd
            and os.stat in os.supports_follow_symlinks and os.scandir in os.supports_fd)


class DirectoryReader:
    def __init__(self, root):
        self.root = absolute(root)
        self.fd = None
        self.chain = []
        self.observed = {}
        self.closed = False

    def __enter__(self):
        anchored = anchored_available()
        # Start at the volume/root, then inspect every parent component.
        current = Path(self.root.anchor)
        parts = self.root.parts[1:]
        flags = (os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
                 | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
                 | getattr(os, "O_NONBLOCK", 0))
        try:
            before = current.lstat()
            require(ordinary(before, directory=True), "not an ordinary evidence directory")
            if anchored:
                self.fd = os.open(current, flags)
                require(ordinary(os.fstat(self.fd), directory=True)
                        and identity(os.fstat(self.fd)) == identity(before),
                        "evidence directory identity changed")
            self.chain.append((current, identity(before)))
            for part in parts:
                current = current / part
                before = (os.stat(part, dir_fd=self.fd, follow_symlinks=False)
                          if anchored else current.lstat())
                require(ordinary(before, directory=True), "not an ordinary evidence directory")
                if anchored:
                    child = os.open(part, flags, dir_fd=self.fd)
                    try:
                        after = os.fstat(child)
                        require(ordinary(after, directory=True) and identity(after) == identity(before),
                                "evidence directory identity changed")
                    except BaseException:
                        os.close(child)
                        raise
                    os.close(self.fd)
                    self.fd = child
                self.chain.append((current, identity(before)))
            self.assert_current()
            return self
        except BaseException:
            self.close()
            raise

    def close(self):
        if self.fd is not None:
            fd, self.fd = self.fd, None
            os.close(fd)
        self.closed = True

    def __exit__(self, *_):
        self.close()

    def _require_open(self):
        require(not self.closed and bool(self.chain), "evidence directory closed")

    def assert_current(self):
        self._require_open()
        for path, expected in self.chain:
            info = path.lstat()
            require(ordinary(info, directory=True) and identity(info) == expected,
                    "evidence directory identity changed")
        if self.fd is not None:
            info = os.fstat(self.fd)
            require(ordinary(info, directory=True) and identity(info) == self.chain[-1][1],
                    "evidence directory identity changed")

    def lstat(self, name):
        self._require_open()
        basename(name)
        return (os.stat(name, dir_fd=self.fd, follow_symlinks=False) if self.fd is not None
                else (self.root / name).lstat())

    def inventory(self, allowed, max_entries):
        self.assert_current()
        names = set()
        with os.scandir(self.fd if self.fd is not None else self.root) as entries:
            for entry in entries:
                name = entry.name
                basename(name)
                require(len(names) < max_entries and allowed(name),
                        "unexpected or excessive evidence entries")
                # Query via the anchored reader rather than trusting a cached
                # DirEntry stat or following a reparse point.
                require(ordinary(self.lstat(name)), "not an ordinary evidence file")
                names.add(name)
        self.assert_current()
        return names

    def verify_readback(self):
        """Reject observed entry drift up to this point; not an atomic snapshot."""
        self.assert_current()
        for name, expected in self.observed.items():
            info = self.lstat(name)
            require(ordinary(info) and fingerprint(info) == expected,
                    "evidence file changed after read")
        self.assert_current()

    def read(self, name, limit):
        basename(name)
        require(type(limit) is int and limit >= 0, "invalid evidence size limit")
        self.assert_current()
        before = self.lstat(name)
        require(ordinary(before) and 0 <= before.st_size <= limit,
                "invalid evidence file type or size")
        flags = (os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
                 | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_CLOEXEC", 0))
        fd = (os.open(name, flags, dir_fd=self.fd) if self.fd is not None
              else os.open(self.root / name, flags))
        # Read only after confirming that the opened handle is the same
        # ordinary single-link file. NONBLOCK prevents a raced FIFO open stall.
        try:
            opened = os.fstat(fd)
            require(ordinary(opened) and fingerprint(opened) == fingerprint(before),
                    "evidence file identity changed")
            self.assert_current()
            with os.fdopen(fd, "rb", closefd=False) as stream:
                raw = stream.read(limit+1)
            after = os.fstat(fd)
            require(ordinary(after) and fingerprint(opened) == fingerprint(after)
                    and len(raw) <= limit and len(raw) == after.st_size,
                    "evidence file changed during read")
            current = self.lstat(name)
            require(ordinary(current) and fingerprint(current) == fingerprint(after),
                    "evidence file replaced during read")
            self.assert_current()
            observed = fingerprint(after)
            require(name not in self.observed or self.observed[name] == observed,
                    "evidence file changed after read")
            self.observed[name] = observed
            return raw
        finally:
            os.close(fd)


def read_file(path, limit):
    path = absolute(path)
    with DirectoryReader(path.parent) as reader:
        return reader.read(path.name, limit)
