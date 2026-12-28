"""Research-only positional reads of synthetic expert ranges in a single pack.

The independently pinned manifest binds each requested byte range, not a
GGUF parser or proof of entire-model identity. A shared read-only descriptor
is held for the scheduler lifetime. No mmap, model, native/GPU or SSD claim.
"""
from __future__ import annotations

import hashlib
import json
import os
import stat
import struct
from dataclasses import dataclass
from time import perf_counter_ns

from file_transfer_scheduler import ExpertTransfers
from native_trace_replay import hex_pin, integer, keys, reject_constant, require, strict_pairs
from transfer_io import Extent, MAX_EXTENTS, MAX_LAB_BYTES, identity, valid_key

PACK_NAME = "experts.pack"
SCHEMA = "ggcore-synthetic-expert-pack-v1"
MAX_PACK = 256 << 20
MAX_MANIFEST = 16 << 20


@dataclass(frozen=True)
class Range:
    offset: int
    extent: Extent


def parse_manifest(raw: bytes, sha256: str) -> tuple[int, dict]:
    """Return disjoint index keyed by raw layer and expert IDs."""
    require(type(raw) is bytes and 0 < len(raw) <= MAX_MANIFEST, "manifest-size")
    require(hashlib.sha256(raw).hexdigest() == hex_pin(sha256, 64), "manifest-pin")
    try:
        doc = json.loads(raw.decode("utf-8"), object_pairs_hook=strict_pairs,
                         parse_constant=reject_constant)
    except (UnicodeError, RecursionError) as exc:
        raise ValueError("manifest-json") from exc
    keys(doc, ("schema", "pack_bytes", "ranges"))
    require(doc["schema"] == SCHEMA, "manifest-schema")
    pack_bytes = integer(doc["pack_bytes"], 1, MAX_PACK)
    rows = doc["ranges"]
    require(type(rows) is list and 1 <= len(rows) <= MAX_EXTENTS, "manifest-ranges")
    ranges, last = {}, (-1, -1)
    for row in rows:
        keys(row, ("layer", "expert", "offset", "size", "sha256"))
        key = (integer(row["layer"], 0, 511), integer(row["expert"], 0, 65535))
        require(key > last, "range-key-order")
        last = key
        offset = integer(row["offset"], 0, pack_bytes - 1)
        extent = Extent(integer(row["size"], 1, MAX_LAB_BYTES), hex_pin(row["sha256"], 64))
        require(offset + extent.size <= pack_bytes, "range-outside-pack")
        ranges[key] = Range(offset, extent)
    end = 0
    for item in sorted(ranges.values(), key=lambda r: r.offset):
        require(item.offset >= end, "overlapping-range")
        end = item.offset + item.extent.size
    return pack_bytes, ranges


class PackedSource:
    """One shared descriptor and per-range SHA verification, no full-pack scan."""

    def __init__(self, root: int, pack_bytes: int, ranges: dict):
        if not hasattr(os, "preadv"):
            raise NotImplementedError("requires positional readinto (preadv)")
        self.root, self.ranges = root, dict(ranges)
        self.fd = os.open(PACK_NAME, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                          dir_fd=root)
        try:
            info = os.fstat(self.fd)
            require(stat.S_ISREG(info.st_mode) and info.st_size == pack_bytes, "pack-file-size")
            self.original = identity(info)
            self.assert_current()
        except BaseException:
            self.close()
            raise

    def assert_current(self):
        require(self.fd is not None, "pack-closed")
        entry = os.stat(PACK_NAME, dir_fd=self.root, follow_symlinks=False)
        require(stat.S_ISREG(entry.st_mode)
                and identity(entry) == identity(os.fstat(self.fd)) == self.original,
                "pack-identity-changed")

    def transfer(self, key, extent, chunk):
        self.assert_current()
        r = self.ranges[key]
        require(r.extent == extent, "range-extent-mismatch")
        return PackedTransfer(self, r, chunk)

    def close(self):
        if self.fd is not None:
            fd, self.fd = self.fd, None
            os.close(fd)


class PackedTransfer:
    """Scheduler-compatible transfer, reservation and scratch remain separate."""

    def __init__(self, source, r: Range, chunk):
        self.source, self.r = source, r
        self.extent, self.done_bytes = r.extent, 0
        self.hasher, self.verified = hashlib.sha256(), False
        self.payload = self.scratch = None
        try:
            self.payload = bytearray(self.extent.size)
            self.scratch = bytearray(min(chunk, self.extent.size))
        except BaseException:
            self.close()
            raise

    @property
    def stage_bytes(self):
        return len(self.scratch) if self.scratch is not None else 0

    def step(self, stats):
        if self.payload is None or self.scratch is None:
            raise RuntimeError("transfer closed")
        if self.done_bytes == self.extent.size:
            self.source.assert_current()
            require(self.hasher.hexdigest() == self.extent.sha256, "range-digest-mismatch")
            self.verified = True
            return True
        n_max = min(self.stage_bytes, self.extent.size - self.done_bytes)
        view = memoryview(self.scratch)[:n_max]
        start = perf_counter_ns()
        stats.read_calls += 1
        try:
            # Directly into the sole staged buffer; no intermediate range copy.
            n = os.preadv(self.source.fd, [view], self.r.offset + self.done_bytes)
        finally:
            stats.read_ns += perf_counter_ns() - start
        require(type(n) is int and 0 < n <= n_max, "short-range-read")
        stats.bytes_read += n
        start = perf_counter_ns()
        part = view[:n]
        self.hasher.update(part)
        self.payload[self.done_bytes:self.done_bytes+n] = part
        stats.copy_hash_ns += perf_counter_ns() - start
        self.done_bytes += n
        stats.bytes_copied += n
        return False

    def finish(self):
        if self.payload is None or not self.verified:
            raise RuntimeError("transfer not verified")
        payload = self.payload
        self.close()
        return payload

    def close(self):
        self.payload = self.scratch = None
        self.verified = False
        # Do not close the shared descriptor; another transfer may reuse it.


class PackedExpertTransfers(ExpertTransfers):
    """Same demand-first scheduler and caps, different bounded storage source."""

    def __init__(self, directory, raw: bytes, sha256: str, **limits):
        pack_bytes, ranges = parse_manifest(raw, sha256)
        self.source = None
        super().__init__(directory, {k: r.extent for k, r in ranges.items()}, **limits)
        try:
            self.source = PackedSource(self.root, pack_bytes, ranges)
        except BaseException:
            self.close()
            raise

    def _new_transfer(self, key, extent):
        return self.source.transfer(key, extent, self.chunk)

    def submit(self, key, *, demand=True):
        # Avoid reusing any cached bytes after detected pack identity drift.
        self._require_open()
        self.source.assert_current()
        return super().submit(key, demand=demand)

    def resident_sha256(self, key):
        self._require_open()
        self.source.assert_current()
        return super().resident_sha256(key)

    def consume_topk(self, keys):
        """Read actual demanded payloads, in order, without exporting a view.

        This synthetic kernel hashes a length-framed ordered row. It does not
        implement expert arithmetic or imply that a native kernel can consume
        this layout. Whole top-k residency is required; no implicit release.
        """
        self._require_open()
        self.source.assert_current()
        require(type(keys) is tuple and 1 <= len(keys) <= 64, "topk-width")
        require(all(valid_key(k) and k in self.extents for k in keys)
                and len(set(keys)) == len(keys)
                and len({k[0] for k in keys}) == 1, "topk-identity")
        h = hashlib.sha256()
        for k in keys:
            resident = self._resident.get(k)
            require(resident is not None and resident[1], "topk-not-demand-resident")
            data = resident[0]
            require(len(data) == self.extents[k].size, "topk-size")
            h.update(struct.pack("<HHQ", *k, len(data)))
            h.update(data)
        self.source.assert_current()
        return h.hexdigest()

    def close(self):
        try:
            super().close()
        finally:
            if self.source is not None:
                self.source.close()
