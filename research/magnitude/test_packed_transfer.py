"""Model-free regression and failure controls for the real packed I/O path."""
import hashlib
import json
import os
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from native_trace_replay import digest, layout_digest
from packed_transfer import (PACK_NAME, SCHEMA, PackedExpertTransfers, parse_manifest)
from packed_route_lab import (CHUNK, RESIDENT, RESERVE, canonical, check_inputs,
                              create_fixture, execute, run_policy)

A, B, C = (3, 4), (3, 5), (3, 6)


class PackedTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        # Layout order differs from key order; gaps must never be read.
        self.data = {A: b"abcdefgh", B: b"1234567", C: b"xyz"}
        image = b"hdr" + self.data[B] + b"gap" + self.data[A] + self.data[C] + b"tail"
        self.path = self.root / PACK_NAME
        self.path.write_bytes(image)
        self.doc = dict(schema=SCHEMA, pack_bytes=len(image), ranges=[
            dict(layer=k[0], expert=k[1], offset=image.index(data), size=len(data),
                 sha256=digest(data)) for k, data in self.data.items()])
        self.raw = canonical(self.doc)
        self.sha = digest(self.raw)

    def lab(self, raw=None, sha=None, **limits):
        raw = self.raw if raw is None else raw
        sha = digest(raw) if sha is None else sha
        opts = dict(resident_bytes=16, stage_bytes=3, chunk_bytes=3, demand_reserve=0)
        opts.update(limits)
        lab = PackedExpertTransfers(self.root, raw, sha, **opts)
        self.addCleanup(lab.close)
        return lab

    def test_actual_positional_reads_and_consumer_digest(self):
        lab = self.lab()
        expected_reads = []
        real = os.preadv
        def track(fd, buffers, offset):
            expected_reads.append((offset, len(buffers[0]), fd))
            return real(fd, buffers, offset)
        with patch("packed_transfer.os.preadv", side_effect=track):
            lab.submit(A); lab.submit(B); lab.run()
        self.assertEqual([(a, b) for a,b,_ in expected_reads],
                         [(13,3),(16,3),(19,2),(3,3),(6,3),(9,1)])
        self.assertEqual({fd for _,_,fd in expected_reads}, {lab.source.fd})
        h = hashlib.sha256()
        for k in (B, A):
            h.update(struct.pack("<HHQ", *k, len(self.data[k]))); h.update(self.data[k])
        self.assertEqual(lab.consume_topk((B,A)), h.hexdigest())
        self.assertNotEqual(lab.consume_topk((A,B)), h.hexdigest())
        self.assertEqual(lab.stats.bytes_read, 15)
        self.assertEqual(lab.stats.bytes_copied, 15)
        self.assertEqual(lab.stats.peak_stage_bytes, 3)
        self.assertEqual(lab.stats.peak_resident_reserved_bytes, 15)
        self.assertEqual(lab.stage_bytes,0)
        lab.release(A); lab.release(B)
        self.assertEqual(lab.reserved_bytes,0)

    def test_strict_manifest_pin(self):
        with self.assertRaisesRegex(ValueError, "manifest-pin"):
            parse_manifest(self.raw, "0"*64)

    def test_duplicate_json_fields(self):
        raw = self.raw.replace(b'"pack_bytes":', b'"pack_bytes":99,"pack_bytes":', 1)
        with self.assertRaisesRegex(ValueError, "duplicate-key"):
            parse_manifest(raw, digest(raw))

    def test_overlap_and_outside_pack(self):
        self.doc["ranges"][0]["offset"] = self.doc["ranges"][1]["offset"]
        raw = canonical(self.doc)
        with self.assertRaisesRegex(ValueError,"overlapping-range"):
            parse_manifest(raw,digest(raw))
        self.doc["ranges"][0]["offset"] = self.doc["pack_bytes"]-1
        raw = canonical(self.doc)
        with self.assertRaisesRegex(ValueError,"range-outside-pack"):
            parse_manifest(raw,digest(raw))

    def test_duplicate_keys_and_bool_offsets(self):
        self.doc["ranges"].append(self.doc["ranges"][-1])
        raw = canonical(self.doc)
        with self.assertRaisesRegex(ValueError,"range-key-order"):
            parse_manifest(raw,digest(raw))
        self.doc["ranges"].pop()
        self.doc["ranges"][0]["offset"] = True
        raw = canonical(self.doc)
        with self.assertRaisesRegex(ValueError,"invalid-integer"):
            parse_manifest(raw,digest(raw))

    def test_symlink_fifo_and_wrong_size_refused(self):
        original = self.path.read_bytes()
        other = self.root / "other"
        other.write_bytes(original)
        self.path.unlink(); self.path.symlink_to(other)
        with self.assertRaises(OSError): self.lab()
        self.path.unlink(); os.mkfifo(self.path)
        with self.assertRaisesRegex(ValueError,"pack-file-size"): self.lab()
        self.path.unlink(); self.path.write_bytes(b"short")
        with self.assertRaisesRegex(ValueError,"pack-file-size"): self.lab()

    def test_tampered_range_and_other_good_range(self):
        changed = bytearray(self.path.read_bytes())
        changed[self.doc["ranges"][0]["offset"]] ^= 1
        self.path.write_bytes(changed)
        lab = self.lab()
        bad = lab.submit(A)
        lab.run()
        self.assertEqual(bad.status,"failed")
        self.assertIsNone(lab.resident_sha256(A))
        self.assertEqual(lab.stats.bytes_discarded,8)
        self.assertEqual(lab.reserved_bytes,0)
        good = lab.submit(B)
        lab.run()
        self.assertEqual(good.status,"resident")

    def test_mid_transfer_pack_replacement(self):
        lab = self.lab()
        ticket = lab.submit(A)
        lab.step()
        replacement = self.root / "replacement"
        replacement.write_bytes(self.path.read_bytes())
        replacement.replace(self.path)
        lab.run()
        self.assertEqual(ticket.status,"failed")
        self.assertEqual(lab.reserved_bytes,0)
        with self.assertRaisesRegex(ValueError,"pack-identity-changed"):
            lab.submit(B)

    def test_stale_cache_after_pack_change_refused(self):
        lab = self.lab()
        lab.submit(A); lab.run()
        with self.path.open("r+b") as f:
            f.seek(0); f.write(b"BAD")
        with self.assertRaisesRegex(ValueError,"pack-identity-changed"):
            lab.submit(A)
        with self.assertRaisesRegex(ValueError,"pack-identity-changed"):
            lab.consume_topk((A,))

    def test_short_read_and_preempt_cleanup(self):
        lab = self.lab()
        spec = lab.submit(A,demand=False); lab.step()
        dem = lab.submit(B); lab.step()
        self.assertEqual(spec.status,"preempted")
        self.assertEqual(lab.stats.bytes_discarded,3)
        with patch("packed_transfer.os.preadv",return_value=0):
            lab.run()
        self.assertEqual(dem.status,"failed")
        self.assertEqual(lab.reserved_bytes,0)
        self.assertEqual(lab.stage_bytes,0)
        self.assertEqual(lab.submit(C).status,"queued")
        lab.run()
        self.assertEqual(lab.consume_topk((C,)), self.row_digest(C))

    def row_digest(self, k):
        return digest(struct.pack("<HHQ",*k,len(self.data[k]))+self.data[k])

    def test_cancel_before_verification_and_shared_fd_lifetime(self):
        lab = self.lab()
        fd = lab.source.fd
        t = lab.submit(A)
        for _ in range(3): lab.step()
        self.assertTrue(lab.cancel(t))
        self.assertEqual(lab.stats.bytes_discarded,8)
        self.assertEqual(lab.reserved_bytes,0)
        self.assertEqual(lab.stage_bytes,0)
        self.assertEqual(os.fstat(fd).st_size,self.doc["pack_bytes"])
        lab.submit(B); lab.run()
        self.assertEqual(lab.consume_topk((B,)),self.row_digest(B))
        lab.close()
        with self.assertRaises(OSError): os.fstat(fd)

    def test_consume_refuses_partial_spec_duplicate_and_cross_layer(self):
        lab = self.lab()
        lab.submit(A,demand=False); lab.run()
        with self.assertRaisesRegex(ValueError,"not-demand-resident"):
            lab.consume_topk((A,))
        lab.submit(A)
        with self.assertRaisesRegex(ValueError,"not-demand-resident"):
            lab.consume_topk((A,B))
        with self.assertRaisesRegex(ValueError,"topk-identity"):
            lab.consume_topk((A,A))
        with self.assertRaisesRegex(ValueError,"topk-identity"):
            lab.consume_topk((A,(0,4)))

    def test_capacity_cannot_borrow_stage_and_spec_reserve(self):
        lab = self.lab(resident_bytes=7, stage_bytes=10, chunk_bytes=10)
        t = lab.submit(A); lab.run()
        self.assertEqual(t.status,"rejected")
        self.assertEqual(lab.stats.read_calls,0)
        spec = self.lab(resident_bytes=8,demand_reserve=2)
        t = spec.submit(A,demand=False); spec.run()
        self.assertEqual(t.status,"rejected")
        self.assertEqual(spec.stats.read_calls,0)


class RouteTests(unittest.TestCase):
    def test_paired_route_exact_counts_and_content(self):
        with tempfile.TemporaryDirectory() as tmp:
            receipt = execute(Path(tmp))
        self.assertEqual(receipt["native_performance"],"NOT_QUALIFIED")
        for pair in receipt["pairs"]:
            base, spec = sorted(pair["runs"],key=lambda r:r["speculate"])
            self.assertEqual(base["route_consumer_sha256"],receipt["synthetic_expected_consumer_sha256"])
            self.assertEqual(spec["route_consumer_sha256"],base["route_consumer_sha256"])
            self.assertEqual(spec["transfer"]["demand_cache_hits"],16)
            self.assertEqual(base["transfer"]["demand_cache_hits"],0)
            self.assertEqual(spec["transfer"]["bytes_read"],1835008)
            self.assertEqual(base["transfer"]["bytes_read"],1572864)
            self.assertEqual((base["demand_ready_steps"],spec["demand_ready_steps"]),(120,40))
            self.assertEqual(spec["idle_work_steps"],100)
            self.assertEqual(base["final_resident_reserved_stage"],[0,0,0])
            self.assertEqual(spec["final_resident_reserved_stage"],[0,0,0])

    def test_whole_topk_refused_before_transfer(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); manifest,trace = create_fixture(root)
            with patch("packed_transfer.os.preadv") as read:
                with self.assertRaisesRegex(ValueError,"whole-topk"):
                    run_policy(root,manifest,digest(manifest),trace,digest(trace),
                               speculate=False,resident=CHUNK)
                read.assert_not_called()

    def test_trace_pack_link_and_native_origin_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest,trace = create_fixture(Path(tmp))
            doc = json.loads(trace)
            doc["fixture_sha256"] = "0"*64
            wrong = canonical(doc)
            with self.assertRaisesRegex(ValueError,"fixture-pack-pin"):
                check_inputs(manifest,digest(manifest),wrong,digest(wrong),RESIDENT)
            doc["fixture_sha256"] = digest(manifest)
            doc["origin_claim"] = "native_observation"
            wrong = canonical(doc)
            with self.assertRaisesRegex(ValueError,"native-trace-not-admitted"):
                check_inputs(manifest,digest(manifest),wrong,digest(wrong),RESIDENT)

    def test_trace_pack_size_disagreement(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest,trace = create_fixture(Path(tmp))
            doc = json.loads(trace)
            for key in ("storage_bytes","host_bytes","device_bytes"):
                doc["extents"][0][key] += 1
            doc["layout_sha256"] = layout_digest(doc["extents"])
            wrong = canonical(doc)
            with self.assertRaisesRegex(ValueError,"trace-pack-layout-mismatch"):
                check_inputs(manifest,digest(manifest),wrong,digest(wrong),RESIDENT)

    def test_no_speculation_steps_means_no_lookahead_reads(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); manifest,trace = create_fixture(root)
            r = run_policy(root,manifest,digest(manifest),trace,digest(trace),
                           speculate=True,idle_steps=0)
        self.assertEqual(r["transfer"]["demand_cache_hits"],0)
        self.assertEqual(r["transfer"]["bytes_read"],r["route_payload_bytes"])
        self.assertEqual(r["idle_work_steps"],0)
        self.assertEqual(r["demand_hits_per_row"][:2],[0,0])

    def test_partial_idle_steps_do_not_change_route_or_leak(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); manifest,trace = create_fixture(root)
            args=(root,manifest,digest(manifest),trace,digest(trace))
            base=run_policy(*args,speculate=False)
            r=run_policy(*args,speculate=True,idle_steps=1)
        self.assertEqual(r["route_consumer_sha256"],base["route_consumer_sha256"])
        self.assertGreater(r["transfer"]["promoted"],0)
        self.assertGreater(r["transfer"]["preempted"],0)
        self.assertEqual(r["final_resident_reserved_stage"],[0,0,0])


if __name__ == "__main__":
    unittest.main()
