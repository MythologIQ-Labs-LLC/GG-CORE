"""Bounded single-worker research scheduler, not GG-CORE's production path."""
from __future__ import annotations

import hashlib
import os
from collections import OrderedDict
from dataclasses import dataclass
from pathlib import Path

from transfer_io import (Extent, FileTransfer, Key, MAX_EXTENTS, MAX_LAB_BYTES,
                         TransferStats, valid_key)


@dataclass
class Ticket:
    """Lab-owned request handle; status is readable, not caller-mutable by contract."""
    key: Key
    demand: bool
    status: str = "queued"


class ExpertTransfers:
    """Demand-first, cooperative one-chunk stepping; no hidden async worker.

    Separate caps cover the output payload (resident + in-flight reservation)
    and scratch bytes. A speculative payload cannot consume demand reserve.
    Completed prefetched payloads can be evicted for demand, but demanded
    residents require explicit release. New unrelated demand preempts active
    speculation at the next step. No auto retries or implicit demand eviction.
    """

    def __init__(self, directory: Path, extents: dict[Key, Extent], *,
                 resident_bytes: int, stage_bytes: int, chunk_bytes: int,
                 demand_reserve: int = 0, max_pending: int = 64):
        limits = (resident_bytes, stage_bytes, chunk_bytes, demand_reserve, max_pending)
        if (any(type(n) is not int for n in limits)
                or not 0 < resident_bytes <= MAX_LAB_BYTES
                or not 0 < chunk_bytes <= stage_bytes <= MAX_LAB_BYTES
                or not 0 <= demand_reserve <= resident_bytes
                or not 0 < max_pending <= MAX_EXTENTS
                or not 0 < len(extents) <= MAX_EXTENTS
                or any(not valid_key(k) or type(e) is not Extent for k, e in extents.items())):
            raise ValueError("invalid lab limits or inventory")
        if os.open not in os.supports_dir_fd or not hasattr(os, "O_NOFOLLOW"):
            raise NotImplementedError("requires dir_fd and no-follow open support")
        self.root = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        self.extents = dict(extents)
        self.resident_cap, self.stage_cap = resident_bytes, stage_bytes
        self.chunk, self.demand_reserve, self.max_pending = chunk_bytes, demand_reserve, max_pending
        self.stats = TransferStats()
        self._demands: OrderedDict[Key, Ticket] = OrderedDict()
        self._specs: OrderedDict[Key, Ticket] = OrderedDict()
        self._resident: OrderedDict[Key, tuple[bytearray, bool]] = OrderedDict()
        self._active: tuple[Ticket, FileTransfer] | None = None
        self._closed = False

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    @property
    def resident_bytes(self) -> int:
        return sum(len(payload) for payload, _ in self._resident.values())

    @property
    def reserved_bytes(self) -> int:
        return self.resident_bytes + (
            self._active[1].extent.size if self._active else 0)

    @property
    def stage_bytes(self) -> int:
        return self._active[1].stage_bytes if self._active else 0

    def _observe_peak(self):
        if self.reserved_bytes > self.resident_cap or self.stage_bytes > self.stage_cap:
            raise RuntimeError("payload cap violated")
        self.stats.peak_resident_reserved_bytes = max(
            self.stats.peak_resident_reserved_bytes, self.reserved_bytes)
        self.stats.peak_stage_bytes = max(self.stats.peak_stage_bytes, self.stage_bytes)

    def _require_open(self):
        if self._closed:
            raise RuntimeError("scheduler closed")

    def submit(self, key: Key, *, demand: bool = True) -> Ticket:
        self._require_open()
        if not valid_key(key) or key not in self.extents or type(demand) is not bool:
            raise ValueError("unknown expert or invalid request")
        if key in self._resident:
            payload, demanded = self._resident[key]
            self._resident[key] = payload, demanded or demand
            if demand:
                self.stats.demand_cache_hits += 1
            return Ticket(key, demand, "resident")
        if self._active and self._active[0].key == key:
            ticket = self._active[0]
            if demand and not ticket.demand:
                ticket.demand = True
                self.stats.promoted += 1
            return ticket
        if key in self._demands:
            return self._demands[key]
        if key in self._specs:
            ticket = self._specs[key]
            if demand:
                self._specs.pop(key)
                ticket.demand = True
                self._demands[key] = ticket
                self.stats.promoted += 1
            return ticket
        if len(self._demands) + len(self._specs) >= self.max_pending:
            if demand and self._specs:
                _, victim = self._specs.popitem(last=True)
                victim.status = "preempted"
                self.stats.preempted += 1
            else:
                self.stats.rejected += 1
                return Ticket(key, demand, "rejected")
        ticket = Ticket(key, demand)
        (self._demands if demand else self._specs)[key] = ticket
        return ticket

    def _abort(self, status: str):
        ticket, transfer = self._active
        self._active = None
        self.stats.bytes_discarded += transfer.done_bytes
        ticket.status = status
        transfer.close()

    def cancel(self, ticket: Ticket) -> bool:
        self._require_open()
        if self._active and self._active[0] is ticket:
            self._abort("cancelled")
        elif self._demands.get(ticket.key) is ticket:
            self._demands.pop(ticket.key)
            ticket.status = "cancelled"
        elif self._specs.get(ticket.key) is ticket:
            self._specs.pop(ticket.key)
            ticket.status = "cancelled"
        else:
            return False
        self.stats.cancelled += 1
        return True

    def release(self, key: Key) -> bool:
        self._require_open()
        return self._resident.pop(key, None) is not None

    def resident_sha256(self, key: Key) -> str | None:
        resident = self._resident.get(key)
        return hashlib.sha256(resident[0]).hexdigest() if resident else None

    def _new_transfer(self, key: Key, extent: Extent) -> FileTransfer:
        """Storage seam; the default remains one regular file per expert."""
        return FileTransfer(self.root, key, extent, self.chunk)

    def _start(self, ticket: Ticket):
        extent = self.extents[ticket.key]
        cap = self.resident_cap if ticket.demand else self.resident_cap - self.demand_reserve
        # Check whether evicting only speculative residents can suffice, before
        # dropping any useful payload. Never borrow from scratch capacity.
        if extent.size > cap or (ticket.demand and
                sum(len(p) for p, demanded in self._resident.values() if demanded)
                + extent.size > cap):
            ticket.status = "rejected"
            self.stats.rejected += 1
            return
        if ticket.demand:
            for key in list(self._resident):
                if self.resident_bytes + extent.size <= cap:
                    break
                if not self._resident[key][1]:
                    self._resident.pop(key)
                    self.stats.evicted_prefetches += 1
        if self.resident_bytes + extent.size > cap:
            ticket.status = "rejected"
            self.stats.rejected += 1
            return
        try:
            transfer = self._new_transfer(ticket.key, extent)
        except (OSError, ValueError, MemoryError):
            ticket.status = "failed"
            self.stats.failed += 1
            return
        self._active = ticket, transfer
        ticket.status = "active"
        self._observe_peak()

    def step(self) -> bool:
        self._require_open()
        if self._active and not self._active[0].demand and self._demands:
            self._abort("preempted")
            self.stats.preempted += 1
        if not self._active:
            queue = self._demands or self._specs
            if not queue:
                return False
            _, ticket = queue.popitem(last=False)
            self._start(ticket)
            if not self._active:
                return True
        ticket, transfer = self._active
        try:
            if transfer.step(self.stats):
                payload = transfer.finish()
                self._resident[ticket.key] = payload, ticket.demand
                self._active = None
                ticket.status = "resident"
                self.stats.completed_transfers += 1
        except (OSError, ValueError, MemoryError):
            self._abort("failed")
            self.stats.failed += 1
        self._observe_peak()
        return True

    def run(self):
        while self.step():
            pass

    def close(self):
        if self._closed:
            return
        try:
            if self._active:
                self.cancel(self._active[0])
            for ticket in list(self._demands.values()) + list(self._specs.values()):
                self.cancel(ticket)
            self._resident.clear()
        finally:
            self._closed = True
            os.close(self.root)
