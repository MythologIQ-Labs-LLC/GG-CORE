from __future__ import annotations
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from adaptive_spec_lab import CHALLENGES, challenge_trace
from native_trace_replay import digest, layout_digest
from packed_route_lab import SIZE, CHUNK, canonical, create_fixture, row_digest_from_fixture
from packed_transfer import PACK_NAME, PackedExpertTransfers
from retained_route_lab import CAPS, MODES, compact, execute, run_retention


class RetentionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.manifest, self.trace = create_fixture(self.root)

    def run_mode(self, mode="demand-lru", cap=4 * SIZE, trace=None, manifest=None):
        trace = self.trace if trace is None else trace
        manifest = self.manifest if manifest is None else manifest
        return run_retention(self.root, manifest, digest(manifest), trace, digest(trace),
                             resident=cap, mode=mode)

    def test_actual_retention_saves_reads_and_preserves_exact_output(self):
        cold, warm = (self.run_mode(m) for m in MODES)
        self.assertEqual((cold["os_read_bytes"], warm["os_read_bytes"]),
                         (24 * SIZE, 8 * SIZE))
        self.assertEqual((cold["os_read_calls"], warm["os_read_calls"]), (96, 32))
        self.assertEqual(warm["hit_count"], 16)
        rows = json.loads(self.trace)["routes"]
        expected = digest(canonical([row_digest_from_fixture(r) for r in rows]))
        self.assertEqual(cold["consumer_sha256"], expected)
        self.assertEqual(warm["consumer_sha256"], expected)

    def test_minimum_capacity_no_gain_and_disjoint_thrashing(self):
        minimum = self.run_mode(cap=2 * SIZE)
        self.assertEqual(minimum["hit_count"], 0)
        trace = challenge_trace(self.trace, CHALLENGES["disjoint-alternation"])
        self.assertEqual(self.run_mode(trace=trace)["hit_count"], 0)
        self.assertEqual(self.run_mode(cap=8 * SIZE, trace=trace)["hit_count"], 24)

    def test_no_current_row_eviction_and_bounded_payloads(self):
        r = self.run_mode()
        self.assertTrue(any(row["evictions"] for row in r["rows"]))
        for row in r["rows"]:
            current = {tuple(k) for k in row["hits"] + row["misses"]}
            self.assertTrue(current.isdisjoint(tuple(k) for k in row["evictions"]))
            self.assertLessEqual(row["resident_bytes"], 4 * SIZE)
        self.assertLessEqual(r["peak_reserved_bytes"], 4 * SIZE)
        self.assertLessEqual(r["peak_stage_bytes"], CHUNK)
        self.assertEqual(r["final_resident_reserved_stage"], [0, 0, 0])
        self.assertEqual(r["hit_bytes"] + r["missed_bytes"], r["demand_bytes"])

    def test_each_run_cold_and_receipts_deterministic(self):
        a, b = self.run_mode(), self.run_mode()
        self.assertEqual(a, b)
        self.assertEqual(a["rows"][0]["hits"], [])

    def test_overcap_refused_before_descriptor_or_transfer(self):
        with patch("retained_route_lab.PackedExpertTransfers") as lab:
            with self.assertRaisesRegex(ValueError, "whole-topk-over-resident-budget"):
                self.run_mode(cap=SIZE)
            lab.assert_not_called()

    def test_corrupt_range_fails_no_retry_and_releases_resources(self):
        doc = json.loads(self.manifest)
        with (self.root / PACK_NAME).open("r+b") as stream:
            stream.seek(doc["ranges"][0]["offset"])
            b = stream.read(1)
            stream.seek(-1, 1)
            stream.write(bytes([b[0] ^ 1]))
        instances = []
        class Observed(PackedExpertTransfers):
            def __init__(self, *args, **kwargs):
                super().__init__(*args, **kwargs)
                instances.append(self)
        with patch("retained_route_lab.PackedExpertTransfers", Observed):
            with self.assertRaisesRegex(ValueError, "retention-demand-failed"):
                self.run_mode()
        self.assertEqual(len(instances), 1)
        lab = instances[0]
        self.assertEqual(lab.stats.failed, 1)
        self.assertEqual(lab.stats.completed_transfers, 0)
        self.assertEqual(lab.reserved_bytes, 0)
        self.assertEqual(lab.stage_bytes, 0)
        self.assertIsNone(lab.source.fd)

    def test_pack_replacement_between_rows_refuses_cached_reuse(self):
        consume = PackedExpertTransfers.consume_topk
        calls = []
        def replace_after_first(lab, keys):
            result = consume(lab, keys)
            calls.append(keys)
            if len(calls) == 1:
                p = self.root / PACK_NAME
                old = self.root / "original.pack"
                p.rename(old)
                p.write_bytes(old.read_bytes())
            return result
        with patch.object(PackedExpertTransfers, "consume_topk", replace_after_first):
            with self.assertRaisesRegex(ValueError, "pack-identity-changed"):
                self.run_mode()
        self.assertEqual(len(calls), 1)

    def test_short_io_measured_and_zero_read_terminal(self):
        real = os.preadv
        def short(fd, views, offset):
            return real(fd, [views[0][:max(1, len(views[0]) // 2)]], offset) if len(views[0]) > 1 else real(fd, views, offset)
        with patch("packed_transfer.os.preadv", short):
            r = self.run_mode()
        self.assertEqual(r["os_read_bytes"], 8 * SIZE)
        self.assertGreater(r["os_read_calls"], 32)
        with patch("packed_transfer.os.preadv", return_value=0) as m:
            with self.assertRaisesRegex(ValueError, "retention-demand-failed"):
                self.run_mode()
            # Stop immediately, cancelling the other queued request.
            self.assertEqual(m.call_count, 1)

    def test_variable_extent_accounting_is_byte_not_count_based(self):
        manifest, trace = json.loads(self.manifest), json.loads(self.trace)
        raw = (self.root / PACK_NAME).read_bytes()
        sizes = {}
        for item in manifest["ranges"]:
            k = item["layer"], item["expert"]
            s = SIZE // 2 if item["expert"] % 2 == 0 else SIZE
            item["size"] = sizes[k] = s
            item["sha256"] = digest(raw[item["offset"]:item["offset"]+s])
        manifest = canonical(manifest)
        trace["fixture_sha256"] = digest(manifest)
        for extent in trace["extents"]:
            s = sizes[(extent["layer"], extent["expert"])]
            for key in ("storage_bytes", "host_bytes", "device_bytes"):
                extent[key] = s
        trace["layout_sha256"] = layout_digest(trace["extents"])
        trace = canonical(trace)
        a = self.run_mode(mode="row-release", cap=3 * SIZE, manifest=manifest, trace=trace)
        b = self.run_mode(cap=3 * SIZE, manifest=manifest, trace=trace)
        self.assertEqual(a["consumer_sha256"], b["consumer_sha256"])
        self.assertEqual(b["os_read_bytes"], 6 * SIZE)
        self.assertEqual(b["hit_bytes"] + b["missed_bytes"], b["demand_bytes"])
        self.assertLessEqual(b["peak_reserved_bytes"], 3 * SIZE)

    def test_matrix_all_caps_and_orders_including_negative_controls(self):
        with tempfile.TemporaryDirectory() as d:
            result = execute(Path(d))
        summary = compact(result)
        self.assertEqual(summary["raw_canonical_sha256"], digest(canonical(result)))
        self.assertEqual(len(result["cases"]), 16)
        self.assertEqual({r["capacity_bytes"] for r in result["cases"]}, set(CAPS))
        for c in result["cases"]:
            a, b = c["trials"]
            self.assertEqual({r["mode"]: r for r in a["runs"]},
                             {r["mode"]: r for r in b["runs"]})
            for run in a["runs"]:
                self.assertEqual(run["consumer_sha256"], c["expected_consumer_sha256"])
                self.assertEqual(run["final_resident_reserved_stage"], [0, 0, 0])


if __name__ == "__main__":
    unittest.main()
