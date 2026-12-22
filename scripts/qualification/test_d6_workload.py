"""Synthetic controls for the read-only D6 workload supplement."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import d6_workload as workload


def request(end, ms, ok=True, served=True, tier="high"):
    return {"t_ms": end, "ms": ms, "ok": ok, "served_by_requested": ok and served,
            "tier": tier, "error": None if ok else "refused"}


class Workload(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.requests = [request(1000, 1000), request(1500, 1000), request(1990, 1000),
                         request(4000, 2000)]
        self.results = {"low": [{"ms": 100, "ok": True}] * 4,
                        "high": [{"ms": 250, "ok": True}, {"ms": 250, "ok": False}]}

    def write(self):
        digests = {}
        for name, rows in self.results.items():
            raw = json.dumps({"results": rows}).encode()
            (self.out / f"receipt-{name}.json").write_bytes(raw)
            digests[name] = {"receipt_sha256": sha256(raw).hexdigest()}
        data = {"measurements": digests, "run": {"requests": self.requests}}
        (self.out / "adaptive-native.json").write_text(json.dumps(data), encoding="utf-8")

    def review(self):
        self.write()
        return workload.review(self.out)

    def test_throughput_turnaround_and_concurrency(self):
        got = self.review()
        self.assertEqual(got["flood"], {
            "requests": 4, "ok": 4, "failed": 0, "served_by_requested_tier": 4, "span_ms": 4000,
            "throughput_rps": 1.0, "peak_in_flight": 2,
            "turnaround_ms": {"p50": 1000, "p95": 2000, "p99": 2000}})
        self.assertEqual(got["tiers"]["low"], {"requests": 4, "ok": 4, "busy_ms": 400, "serial_rps": 10.0})
        self.assertEqual(got["tiers"]["high"]["serial_rps"], 2.0)
        self.assertEqual(got["unmeasured"], workload.UNMEASURED)
        self.assertEqual(got["classification"], "DEV-RUN")

    def test_adjacent_requests_do_not_overlap(self):
        self.assertEqual(workload.peak_in_flight([(0, 1000), (1000, 2000), (2000, 3000)]), 1)
        self.assertEqual(workload.peak_in_flight([(0, 1000), (500, 2000), (500, 1200), (3000, 4000)]), 3)

    def test_recording_resolution_is_not_concurrency(self):
        # One client: a computed start falls up to about 17 ms before the previous completion.
        self.assertEqual(workload.peak_in_flight([(0, 1000), (983, 2000), (1983, 3000)]), 1)
        self.assertEqual(workload.peak_in_flight([(0, 18), (0, 5)]), 0)
        self.assertEqual(workload.peak_in_flight([(0, 1000), (981, 2000)]), 2)

    def test_failed_and_unattributed_requests_are_not_throughput(self):
        self.requests = [request(1000, 1000), request(2000, 1000, ok=False),
                         request(3000, 1000, served=False), request(4000, 1000)]
        got = self.review()["flood"]
        self.assertEqual((got["ok"], got["failed"], got["served_by_requested_tier"]), (3, 1, 2))
        self.assertEqual(got["throughput_rps"], 0.5)
        self.assertEqual(got["turnaround_ms"]["p50"], 1000)

    def test_all_failed_has_no_turnaround(self):
        self.requests = [request(1000, 500, ok=False), request(2000, 500, ok=False)]
        got = self.review()["flood"]
        self.assertIsNone(got["turnaround_ms"])
        self.assertEqual(got["throughput_rps"], 0.0)

    def test_malformed_evidence_is_refused(self):
        bad = [[], [request(1000, -1)], [request(1000, float("nan"))], [request(1000.5, 10)],
               [request(1000, "10")], [request(1000, 0)], [dict(request(1000, 10), ok=1)],
               [request(1000, 10, tier="other")], [{"t_ms": 1000}], None]
        for rows in bad:
            with self.subTest(rows=rows):
                self.requests = rows
                self.write()
                with self.assertRaises((ValueError, TypeError, KeyError)):
                    workload.review(self.out)

    def test_changed_tier_receipt_is_refused(self):
        self.write()
        (self.out / "receipt-low.json").write_bytes(b'{"results": [{"ms": 1, "ok": true}]}')
        with self.assertRaises(ValueError):
            workload.review(self.out)

    def test_main_reports_invalid_without_raising(self):
        import contextlib
        import io
        import sys
        argv, sys.argv = sys.argv, ["d6_workload.py", str(self.out / "missing")]
        self.addCleanup(setattr, sys, "argv", argv)
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            self.assertEqual(workload.main(), 2)
        self.assertEqual(json.loads(printed.getvalue())["screen"], "INVALID")


if __name__ == "__main__":
    unittest.main()
