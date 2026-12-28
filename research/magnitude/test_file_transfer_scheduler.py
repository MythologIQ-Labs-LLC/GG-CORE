"""Executable synthetic file I/O, never native inference."""
import hashlib
import os
import tempfile
import unittest
from pathlib import Path

from file_transfer_lab import CHUNK, SIZE, create_fixture, exercise
from file_transfer_scheduler import ExpertTransfers
from transfer_io import Extent, FileTransfer, TransferStats, filename

A, B, C = (0, 0), (0, 1), (0, 2)


class TransferTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.extents = {}
        for i, key in enumerate((A, B, C)):
            data = bytes([i + 1]) * 8
            (self.root / filename(key)).write_bytes(data)
            self.extents[key] = Extent(len(data), hashlib.sha256(data).hexdigest())

    def lab(self, **kwargs):
        defaults = dict(resident_bytes=16, stage_bytes=3, chunk_bytes=3,
                        demand_reserve=0, max_pending=4)
        defaults.update(kwargs)
        lab = ExpertTransfers(self.root, self.extents, **defaults)
        self.addCleanup(lab.close)
        return lab

    def assert_empty(self, lab):
        self.assertEqual((lab.resident_bytes, lab.reserved_bytes, lab.stage_bytes), (0, 0, 0))

    def test_demand_is_selected_before_queued_speculation(self):
        lab = self.lab()
        spec, demand = lab.submit(B, demand=False), lab.submit(A)
        lab.step()
        self.assertEqual((spec.status, demand.status), ("queued", "active"))
        self.assertEqual((lab.resident_bytes, lab.reserved_bytes, lab.stage_bytes), (0, 8, 3))
        self.assertIsNone(lab.resident_sha256(A))
        lab.run()
        self.assertEqual((spec.status, demand.status), ("resident", "resident"))
        self.assertEqual(lab.stats.read_calls, 6)
        self.assertEqual(lab.resident_sha256(A), self.extents[A].sha256)
        self.assertEqual(lab.stats.peak_resident_reserved_bytes, 16)
        self.assertEqual(lab.stats.peak_stage_bytes, 3)

    def test_unrelated_demand_preempts_active_speculation(self):
        lab = self.lab()
        spec = lab.submit(B, demand=False)
        lab.step()
        demand = lab.submit(A)
        lab.step()
        self.assertEqual((spec.status, demand.status), ("preempted", "active"))
        self.assertEqual(lab.stats.bytes_discarded, 3)
        self.assertEqual(lab.stats.preempted, 1)
        self.assertIsNone(lab.resident_sha256(B))
        lab.run()
        self.assertEqual(lab.stats.bytes_read, 11)
        self.assertEqual(lab.stats.bytes_copied, 11)
        self.assertEqual(lab.resident_bytes, 8)
        self.assertTrue(lab.release(A))
        self.assert_empty(lab)

    def test_same_active_key_promotes_without_reread(self):
        lab = self.lab()
        spec = lab.submit(A, demand=False)
        lab.step()
        self.assertIs(lab.submit(A), spec)
        lab.run()
        self.assertEqual(spec.status, "resident")
        self.assertTrue(spec.demand)
        self.assertEqual(lab.stats.bytes_read, 8)
        self.assertEqual(lab.stats.promoted, 1)
        self.assertEqual(lab.stats.bytes_discarded, 0)

    def test_queued_key_promotes_and_deduplicates(self):
        lab = self.lab()
        first = lab.submit(B, demand=False)
        second = lab.submit(A, demand=False)
        self.assertIs(lab.submit(A), second)
        self.assertIs(lab.submit(A, demand=False), second)
        lab.step()
        self.assertEqual((first.status, second.status), ("queued", "active"))
        self.assertEqual(lab.stats.promoted, 1)

    def test_reservation_and_staging_are_distinct(self):
        lab = self.lab(resident_bytes=7, stage_bytes=8)
        ticket = lab.submit(A)
        lab.run()
        self.assertEqual(ticket.status, "rejected")
        self.assertEqual(lab.stats.read_calls, 0)
        self.assert_empty(lab)

    def test_prefetch_reserve_does_not_steal_demand_capacity(self):
        lab = self.lab(demand_reserve=9)
        a = lab.submit(A, demand=False)
        lab.run()
        self.assertEqual(a.status, "rejected")
        self.assertEqual(lab.stats.bytes_read, 0)
        b = lab.submit(B)
        lab.run()
        self.assertEqual(b.status, "resident")

    def test_demand_evicts_speculation_only(self):
        lab = self.lab(resident_bytes=8)
        lab.submit(A, demand=False)
        lab.run()
        ticket = lab.submit(B)
        lab.run()
        self.assertEqual(ticket.status, "resident")
        self.assertIsNone(lab.resident_sha256(A))
        self.assertEqual(lab.stats.evicted_prefetches, 1)
        rejected = lab.submit(C)
        lab.run()
        self.assertEqual(rejected.status, "rejected")
        self.assertEqual(lab.resident_sha256(B), self.extents[B].sha256)
        self.assertTrue(lab.release(B))
        self.assertFalse(lab.release(B))
        self.assertEqual(lab.submit(C).status, "queued")
        lab.run()
        self.assertEqual(lab.resident_sha256(C), self.extents[C].sha256)

    def test_promoted_resident_is_not_evicted(self):
        lab = self.lab(resident_bytes=8)
        lab.submit(A, demand=False)
        lab.run()
        self.assertEqual(lab.submit(A).status, "resident")
        self.assertEqual(lab.stats.demand_cache_hits, 1)
        ticket = lab.submit(B)
        lab.run()
        self.assertEqual(ticket.status, "rejected")
        self.assertEqual(lab.stats.evicted_prefetches, 0)

    def test_cancel_active_after_last_chunk_but_before_validation(self):
        lab = self.lab(resident_bytes=8)
        ticket = lab.submit(A)
        for _ in range(3):
            lab.step()
        self.assertEqual(lab.stats.bytes_read, 8)
        self.assertEqual(lab.resident_bytes, 0)
        self.assertTrue(lab.cancel(ticket))
        self.assertFalse(lab.cancel(ticket))
        self.assertEqual(ticket.status, "cancelled")
        self.assertEqual(lab.stats.bytes_discarded, 8)
        self.assert_empty(lab)
        next_ticket = lab.submit(B)
        lab.run()
        self.assertEqual(next_ticket.status, "resident")
        self.assertFalse(lab.cancel(next_ticket))

    def test_cancel_queued_and_capacity_recovery(self):
        lab = self.lab(max_pending=1)
        a = lab.submit(A)
        self.assertTrue(lab.cancel(a))
        self.assertFalse(lab.cancel(a))
        b = lab.submit(A)
        self.assertIsNot(a, b)
        self.assertFalse(lab.cancel(a))
        lab.run()
        self.assertEqual(b.status, "resident")
        self.assertEqual(lab.stats.cancelled, 1)

    def test_queue_bound_prefers_demand(self):
        lab = self.lab(max_pending=1)
        spec = lab.submit(A, demand=False)
        self.assertIs(lab.submit(A, demand=False), spec)
        demand = lab.submit(B)
        self.assertEqual(spec.status, "preempted")
        self.assertEqual(lab.submit(C).status, "rejected")
        lab.run()
        self.assertEqual(demand.status, "resident")
        self.assertEqual(lab.stats.preempted, 1)
        self.assertEqual(lab.stats.rejected, 1)
        self.assertEqual(lab.stats.bytes_read, 8)

    def test_digest_mismatch_never_publishes_and_recovers(self):
        (self.root / filename(A)).write_bytes(b"z" * 8)
        lab = self.lab(resident_bytes=8)
        a = lab.submit(A)
        lab.run()
        self.assertEqual(a.status, "failed")
        self.assertEqual(lab.stats.failed, 1)
        self.assertEqual(lab.stats.bytes_discarded, 8)
        self.assertIsNone(lab.resident_sha256(A))
        self.assert_empty(lab)
        b = lab.submit(B)
        lab.run()
        self.assertEqual(b.status, "resident")

    def test_mid_transfer_path_replacement_refused(self):
        lab = self.lab()
        a = lab.submit(A)
        lab.step()
        path = self.root / filename(A)
        replacement = self.root / "replacement"
        replacement.write_bytes(path.read_bytes())
        replacement.replace(path)
        lab.run()
        self.assertEqual(a.status, "failed")
        self.assert_empty(lab)

    def test_mid_transfer_truncation_refused(self):
        lab = self.lab()
        a = lab.submit(A)
        lab.step()
        (self.root / filename(A)).write_bytes(b"")
        lab.run()
        self.assertEqual(a.status, "failed")
        self.assert_empty(lab)

    def test_symlink_fifo_and_wrong_initial_size_fail_without_reads(self):
        path = self.root / filename(A)
        path.unlink()
        path.symlink_to(self.root / filename(B))
        lab = self.lab()
        for action in ("symlink", "fifo", "wrong_size"):
            if action != "symlink":
                path.unlink()
                if action == "fifo":
                    os.mkfifo(path)
                else:
                    path.write_bytes(b"z")
            ticket = lab.submit(A)
            lab.run()
            self.assertEqual(ticket.status, "failed", action)
            self.assert_empty(lab)
        self.assertEqual(lab.stats.read_calls, 0)
        self.assertEqual(lab.stats.failed, 3)

    def test_close_cancels_and_reclaims(self):
        lab = self.lab()
        resident = lab.submit(A)
        lab.run()
        active = lab.submit(B)
        lab.step()
        queued = lab.submit(C, demand=False)
        root_fd, transfer_fd = lab.root, lab._active[1].stream.fileno()
        lab.close()
        lab.close()
        self.assertEqual((resident.status, active.status, queued.status),
                         ("resident", "cancelled", "cancelled"))
        self.assert_empty(lab)
        self.assertEqual(lab.stats.cancelled, 2)
        for fd in (root_fd, transfer_fd):
            with self.assertRaises(OSError):
                os.fstat(fd)
        with self.assertRaises(RuntimeError):
            lab.step()

    def test_invalid_key_and_limits(self):
        for kwargs in (dict(resident_bytes=True), dict(chunk_bytes=0),
                       dict(stage_bytes=1), dict(demand_reserve=17),
                       dict(max_pending=0)):
            with self.assertRaises(ValueError):
                self.lab(**kwargs)
        lab = self.lab()
        for key in ((True, 0), (-1, 0), ("..", 0), (0, 65536), (2, 2), [0, 0]):
            with self.assertRaises(ValueError):
                lab.submit(key)
        with self.assertRaises(ValueError):
            Extent(0, "0" * 64)
        with self.assertRaises(ValueError):
            Extent(8, "invalid")
        with self.assertRaises(OSError):
            link = self.root / "alias"
            link.symlink_to(self.root, target_is_directory=True)
            ExpertTransfers(link, self.extents, resident_bytes=16, stage_bytes=3, chunk_bytes=3)

    def test_transfer_requires_integrity_before_finish(self):
        fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            transfer = FileTransfer(fd, A, self.extents[A], 3)
            try:
                stats = TransferStats()
                with self.assertRaises(RuntimeError):
                    transfer.finish()
                for _ in range(3):
                    self.assertFalse(transfer.step(stats))
                with self.assertRaises(RuntimeError):
                    transfer.finish()
                self.assertTrue(transfer.step(stats))
                self.assertEqual(hashlib.sha256(transfer.finish()).hexdigest(),
                                 self.extents[A].sha256)
            finally:
                transfer.close()
        finally:
            os.close(fd)

    def test_matched_lab_routes_and_measured_io(self):
        extents = create_fixture(self.root)
        baseline = exercise(self.root, extents, False)
        speculative = exercise(self.root, extents, True)
        self.assertEqual(baseline["route"], speculative["route"])
        self.assertEqual(baseline["digests"], speculative["digests"])
        self.assertEqual(baseline["counters"]["bytes_read"], 2 * SIZE)
        self.assertEqual(speculative["counters"]["bytes_read"], 2 * SIZE + CHUNK)
        self.assertEqual(speculative["counters"]["bytes_discarded"], CHUNK)
        self.assertEqual(speculative["counters"]["demand_cache_hits"], 1)
        self.assertEqual(speculative["counters"]["preempted"], 1)
        for outcome in (baseline, speculative):
            self.assertEqual(set(outcome["final_payload_bytes"].values()), {0})
            self.assertLessEqual(outcome["counters"]["peak_stage_bytes"], CHUNK)
            self.assertLessEqual(outcome["counters"]["peak_resident_reserved_bytes"], 3 * SIZE)
            self.assertEqual(outcome["counters"]["failed"], 0)
            self.assertEqual(outcome["counters"]["rejected"], 0)


if __name__ == "__main__":
    unittest.main()
