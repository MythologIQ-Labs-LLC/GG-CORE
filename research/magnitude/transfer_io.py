"""Research-only, read-only synthetic expert file transfers (Linux lab).

Unbuffered reads from one pinned regular file into a bounded scratch buffer.
The output remains private to this transfer until size, identity and digest
checks pass. No real model, device allocation, DMA or production path support.
"""
from __future__ import annotations

import hashlib
import os
import re
import stat
from dataclasses import dataclass
from time import perf_counter_ns

Key = tuple[int, int]
MAX_EXTENTS = 65_536
MAX_LAB_BYTES = 64 << 20


def valid_key(key: Key) -> bool:
    return (type(key) is tuple and len(key) == 2
            and all(type(n) is int and 0 <= n <= 65_535 for n in key))


@dataclass(frozen=True)
class Extent:
    size: int
    sha256: str

    def __post_init__(self):
        if (type(self.size) is not int or not 0 < self.size <= MAX_LAB_BYTES
                or type(self.sha256) is not str
                or re.fullmatch(r"[0-9a-f]{64}", self.sha256) is None):
            raise ValueError("invalid extent")


def filename(key: Key) -> str:
    if not valid_key(key):
        raise ValueError("invalid expert key")
    return f"expert-{key[0]}-{key[1]}.bin"


def identity(st: os.stat_result) -> tuple:
    return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns


@dataclass
class TransferStats:
    read_calls: int = 0
    bytes_read: int = 0
    bytes_copied: int = 0
    bytes_discarded: int = 0
    read_ns: int = 0
    copy_hash_ns: int = 0
    peak_stage_bytes: int = 0
    peak_resident_reserved_bytes: int = 0
    completed_transfers: int = 0
    demand_cache_hits: int = 0
    preempted: int = 0
    promoted: int = 0
    evicted_prefetches: int = 0
    cancelled: int = 0
    rejected: int = 0
    failed: int = 0


class FileTransfer:
    """One active transfer. Only finish() can transfer ownership of payload."""

    def __init__(self, dir_fd: int, key: Key, extent: Extent,
                 chunk_bytes: int):
        self.extent = extent
        self.name = filename(key)
        self.dir_fd = dir_fd
        self.done_bytes = 0
        self.verified = False
        if type(chunk_bytes) is not int or not 0 < chunk_bytes <= MAX_LAB_BYTES:
            raise ValueError("invalid chunk limit")
        self.hasher = hashlib.sha256()
        self.stream = None
        self.payload = self.scratch = None
        # O_NONBLOCK prevents waiting on a malicious FIFO before fstat rejects it.
        fd = os.open(self.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                     dir_fd=dir_fd)
        try:
            st = os.fstat(fd)
            if not stat.S_ISREG(st.st_mode) or st.st_size != extent.size:
                raise ValueError("not a pinned regular extent")
            self.original_identity = identity(st)
            self.stream = os.fdopen(fd, "rb", buffering=0)
        except BaseException:
            os.close(fd)
            raise
        try:
            self.payload = bytearray(extent.size)
            self.scratch = bytearray(min(chunk_bytes, extent.size))
        except BaseException:
            self.close()
            raise

    @property
    def stage_bytes(self) -> int:
        return len(self.scratch) if self.scratch is not None else 0

    def step(self, stats: TransferStats) -> bool:
        """Read at most one scratch chunk; return true only at exact EOF."""
        if self.stream is None or self.payload is None or self.scratch is None:
            raise RuntimeError("transfer closed")
        if self.done_bytes == self.extent.size:
            # Exact length and directory entry binding, checked at commit.
            # A pathname replacement is refused even when old fd stays readable.
            current = os.stat(self.name, dir_fd=self.dir_fd, follow_symlinks=False)
            if (identity(os.fstat(self.stream.fileno())) != self.original_identity
                    or identity(current) != self.original_identity
                    or not stat.S_ISREG(current.st_mode)
                    or self.hasher.hexdigest() != self.extent.sha256):
                raise ValueError("extent changed or digest mismatch")
            self.verified = True
            return True
        n_max = min(self.stage_bytes, self.extent.size - self.done_bytes)
        view = memoryview(self.scratch)[:n_max]
        start = perf_counter_ns()
        stats.read_calls += 1
        try:
            n = self.stream.readinto(view)
        finally:
            stats.read_ns += perf_counter_ns() - start
        if n is None or not 0 < n <= n_max:
            raise ValueError("short extent read")
        stats.bytes_read += n
        start = perf_counter_ns()
        part = view[:n]
        self.hasher.update(part)
        self.payload[self.done_bytes:self.done_bytes + n] = part
        stats.copy_hash_ns += perf_counter_ns() - start
        self.done_bytes += n
        stats.bytes_copied += n
        return False

    def finish(self) -> bytearray:
        """Caller must have observed the verified step() result."""
        payload = self.payload
        if payload is None or not self.verified:
            raise RuntimeError("transfer not verified")
        self.close()
        return payload

    def close(self) -> None:
        self.payload = self.scratch = None
        self.verified = False
        if self.stream is not None:
            stream, self.stream = self.stream, None
            stream.close()
