"""Actual model-free V1 collection, independent receipt verification and tamper controls."""
import contextlib
import io
import json
import os
from pathlib import Path
import socket
import tempfile
import unittest

import paired_collect as collector
import paired_custody as c
import collection_receipts as receipts
from test_paired_collect import inputs, Peer, endpoint_for_test


@unittest.skipUnless(hasattr(socket, "AF_UNIX"), "requires synthetic socketpair")
class ReceiptTests(unittest.TestCase):
    def collect(self, fault=None):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.out = root / "collection"
        self.inputs = inputs(timeout_ms=60 if fault == "deadline" else 1500)
        endpoint = root / "peer.sock"
        with Peer(endpoint, self.inputs, fault):
            self.complete = collector.collect(*self.inputs, endpoint_for_test(endpoint), self.out, Peer.token)
        self.pin = c.hash_bytes((self.out / receipts.INDEX).read_bytes())
        return root

    def verify(self):
        return receipts.verify(*self.inputs, self.out, self.pin)

    def read(self, name):
        return json.loads((self.out / name).read_bytes())

    def write(self, name, value):
        (self.out / name).write_bytes(c.canonical(value))

    def reseal(self):
        # An attacker who can recompute an index cannot replace the actual
        # independent pin. Use a fresh synthetic pin to test *semantic* guards.
        (self.out / receipts.INDEX).unlink()
        written = {p.name: c.hash_bytes(p.read_bytes()) for p in self.out.iterdir()}
        self.write(receipts.INDEX, receipts.seal(self.out, written))
        self.pin = c.hash_bytes((self.out / receipts.INDEX).read_bytes())

    def update_bundle(self, bundle):
        """Keep aggregate report/result consistent to isolate semantic mutants."""
        self.write("captures.json", bundle)
        r = receipts.report_for(*self.inputs[:6], bundle, self.read("collection.json")["transport"])
        self.write("report.json", r)
        old = self.read("result.json")
        self.write("result.json", receipts.result(old["outcome"], c.hash_bytes(c.canonical(bundle)),
                                                   len(bundle["captures"]), old["scheduled_cells"]))

    def cli(self, root):
        args = ["--collection", str(self.out), "--index-sha256", self.pin]
        for idx, name in enumerate(("panel", "profile", "plan", "settings")):
            obj, digest = self.inputs[2*idx:2*idx+2]
            path = root / (name + ".json")
            path.write_bytes(c.canonical(obj))
            args += ["--"+name, str(path), "--"+name+"-sha256", digest]
        with contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(io.StringIO()):
            rc = receipts.main(args)
        return rc, out.getvalue()

    def test_complete_receipt_and_cli(self):
        root = self.collect()
        self.assertTrue(self.complete)
        report = self.verify()
        self.assertTrue(report["integrity_verified"])
        self.assertEqual(report["observed_cells"], 8)
        self.assertEqual(report["files"], 28)
        self.assertFalse(report["evidence_attested"])
        self.assertFalse(report["release_authorized"])
        self.assertEqual(report["cache_conditions"], receipts.CACHE)
        self.assertEqual(report["status"], "HOLD")
        rc, raw = self.cli(root)
        self.assertEqual(rc, 0)
        self.assertEqual(json.loads(raw), report)
        self.assertEqual(self.read("report.json")["paired"]["cache_conditions"], receipts.CACHE)
        for cap in self.read("captures.json")["captures"]:
            self.assertEqual(self.read(cap["tag"] + ".exchange.json")["post_roster"], "MATCHED")

    def test_stopped_prefix_receipts(self):
        for fault in ("auth", "roster", "wrong-id", "missing", "count", "cancel", "deadline", "text-cap"):
            with self.subTest(fault=fault):
                root = self.collect(fault)
                self.assertFalse(self.complete)
                report = self.verify()
                self.assertTrue(report["integrity_verified"])
                self.assertEqual(report["campaign_outcome"], "stopped")
                self.assertEqual(report["observed_cells"], 0 if fault == "auth" else 1)
                rc, _ = self.cli(root)
                self.assertEqual(rc, 2)

    def test_pin_and_raw_file_tamper(self):
        root = self.collect()
        old_pin = self.pin
        f = self.out / "report.json"
        f.write_bytes(f.read_bytes()+b" ")
        with self.assertRaisesRegex(ValueError, "file digest mismatch|file type or size"):
            self.verify()
        self.reseal()
        new_pin = self.pin
        self.assertNotEqual(old_pin, new_pin)
        self.pin = old_pin
        with self.assertRaisesRegex(ValueError, "index digest mismatch"):
            self.verify()
        rc, _ = self.cli(root)
        self.assertEqual(rc, 1)

    def test_wrong_independent_pin_and_same_size_tamper(self):
        self.collect()
        old = self.pin
        self.pin = "0"*64
        with self.assertRaisesRegex(ValueError, "index digest mismatch"):
            self.verify()
        self.pin = old
        name = self.read("captures.json")["captures"][0]["tag"]+".observation.json"
        path = self.out / name
        raw = path.read_bytes()
        path.write_bytes(raw.replace(b"NOT_OBSERVED", b"BAD_OBSERVED"))
        self.assertEqual(len(raw), len(path.read_bytes()))
        with self.assertRaisesRegex(ValueError, "file digest mismatch"):
            self.verify()

    def test_no_index_and_extra_entries(self):
        self.collect()
        (self.out / receipts.INDEX).unlink()
        with self.assertRaisesRegex(ValueError, "unsealed"):
            self.verify()
        self.reseal_after_missing()
        (self.out / "unexpected.txt").write_text("extra")
        with self.assertRaisesRegex(ValueError, "unexpected"):
            self.verify()

    def reseal_after_missing(self):
        written = {p.name: c.hash_bytes(p.read_bytes()) for p in self.out.iterdir()}
        self.write(receipts.INDEX, receipts.seal(self.out, written))
        self.pin = c.hash_bytes((self.out / receipts.INDEX).read_bytes())

    def test_missing_and_orphan_cell_receipts(self):
        self.collect()
        caps = self.read("captures.json")["captures"]
        name = caps[0]["tag"] + ".exchange.json"
        raw = (self.out / name).read_bytes()
        (self.out / name).unlink()
        self.reseal()
        with self.assertRaisesRegex(ValueError, "per-cell evidence missing"):
            self.verify()
        (self.out / name).write_bytes(raw)
        (self.out / ("f"*32 + ".exchange.json")).write_bytes(raw)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "orphan"):
            self.verify()

    def test_capture_aggregate_mismatch_with_valid_index(self):
        self.collect()
        cap = self.read("captures.json")["captures"][0]
        name = cap["tag"]+".capture.json"
        cap["stdout_text"] = "tampered"
        self.write(name, cap)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "capture differs"):
            self.verify()

    def test_rehashed_forged_cache_claim_refused(self):
        self.collect()
        bundle = self.read("captures.json")
        cap = bundle["captures"][0]
        name = cap["tag"]+".observation.json"
        observation = self.read(name)
        observation["cache_state"] = "COLD_PROVEN"
        self.write(name, observation)
        cap["cache_evidence_sha256"] = c.hash_bytes(c.canonical(observation))
        self.write(cap["tag"]+".capture.json", cap)
        self.update_bundle(bundle)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "cache declaration"):
            self.verify()

    def test_rehashed_wrong_request_id_and_post_roster_refused(self):
        for field, value in (("request_id", 99), ("post_roster", "NOT_CHECKED")):
            with self.subTest(field=field):
                self.collect()
                tag = self.read("captures.json")["captures"][0]["tag"]
                name = tag+".exchange.json"
                exchange = self.read(name)
                exchange[field] = value
                self.write(name, exchange)
                self.reseal()
                with self.assertRaisesRegex(ValueError, "exchange receipt|roster custody"):
                    self.verify()

    def test_rehashed_usage_mismatch_refused(self):
        self.collect()
        tag = self.read("captures.json")["captures"][0]["tag"]
        name = tag+".exchange.json"
        exchange = self.read(name)
        exchange["usage"]["completion_tokens"] += 1
        self.write(name, exchange)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "terminal/exchange"):
            self.verify()

    def test_rehashed_report_and_unsupported_measurement_refused(self):
        self.collect()
        report = self.read("report.json")
        report["cache_conditions"] = "OBSERVED"
        self.write("report.json", report)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "report differs"):
            self.verify()
        bundle = self.read("captures.json")
        cap = bundle["captures"][0]
        cap["peak_working_set_bytes"] = 100
        cap["peak_sample_sha256"] = "a"*64
        self.write(cap["tag"]+".capture.json", cap)
        self.update_bundle(bundle)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "unsupported collector measurement"):
            self.verify()

    def test_rehashed_prefix_gap_and_false_complete_refused(self):
        self.collect()
        bundle = self.read("captures.json")
        cap = bundle["captures"].pop(0)
        for part in ("observation", "capture", "exchange"):
            (self.out / (cap["tag"]+"."+part+".json")).unlink()
        self.update_bundle(bundle)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "serial plan prefix"):
            self.verify()
        self.collect("auth")
        r = self.read("result.json")
        r["outcome"] = "complete"
        self.write("result.json", r)
        self.reseal()
        with self.assertRaisesRegex(ValueError, "complete claim"):
            self.verify()

    def test_symlink_refused(self):
        self.collect()
        path = self.out / "collection.json"
        target = self.out.parent / "other"
        target.write_bytes(path.read_bytes())
        path.unlink()
        try:
            path.symlink_to(target)
        except OSError:
            self.skipTest("symlinks unavailable on this host")
        with self.assertRaisesRegex(ValueError, "ordinary evidence file"):
            self.verify()

    def test_seal_refuses_changed_writer_digest(self):
        self.collect()
        (self.out / receipts.INDEX).unlink()
        written = {p.name: c.hash_bytes(p.read_bytes()) for p in self.out.iterdir()}
        written["report.json"] = "0"*64
        with self.assertRaisesRegex(ValueError, "changed before sealing"):
            receipts.seal(self.out, written)


if __name__ == "__main__":
    unittest.main()
