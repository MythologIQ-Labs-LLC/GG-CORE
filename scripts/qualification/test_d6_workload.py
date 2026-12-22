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
            "throughput_rps": 1.0, "peak_in_flight": 2, "tokens": None,
            "turnaround_ms": {"p50": 1000, "p95": 2000, "p99": 2000}})
        self.assertEqual(got["tiers"]["low"], {"requests": 4, "ok": 4, "busy_ms": 400, "serial_rps": 10.0,
                                              "tokens": None, "cpu": None})
        self.assertEqual(got["tiers"]["high"]["serial_rps"], 2.0)
        self.assertEqual(got["unmeasured"], workload.UNMEASURED)
        self.assertEqual(got["classification"], "DEV-RUN")

    def measured(self):
        usage = {"prompt": 9, "completion": 5, "generated": 5}
        self.requests = [dict(r, tokens=usage, daemon_cpu_ms=700) for r in self.requests]
        self.results = {name: [dict(r, tokens=usage, daemon_cpu_ms=400) for r in rows]
                        for name, rows in self.results.items()}

    def test_tokens_and_cpu_are_reported_when_every_request_has_them(self):
        self.measured()
        self.results["high"][1].update(tokens={"prompt": None, "completion": None, "generated": None})
        got = self.review()
        self.assertEqual(got["flood"]["tokens"], {"basis": "completion", "tokens": 20, "tokens_per_s": 5.0})
        self.assertEqual(got["tiers"]["low"]["tokens"], {"basis": "completion", "tokens": 20, "tokens_per_s": 50.0})
        self.assertEqual(got["tiers"]["low"]["cpu"], {"cpu_ms": 1600, "cpu_ms_per_token": 80.0, "cpu_per_wall": 4.0})
        # The failed high request carries no usage and is not counted.
        self.assertEqual(got["tiers"]["high"]["cpu"], {"cpu_ms": 400, "cpu_ms_per_token": 80.0, "cpu_per_wall": 1.6})
        self.assertEqual(got["unmeasured"], ["gpu_efficiency", "retries"])

    def test_one_missing_count_keeps_the_measure_unmeasured(self):
        for field, missing, names in (("tokens", {"prompt": 9, "completion": None, "generated": None},
                                       ["token_throughput", "cpu_efficiency"]),
                                      ("tokens", None, ["token_throughput", "cpu_efficiency"]),
                                      ("tokens", {"completion": True, "generated": True},
                                       ["token_throughput", "cpu_efficiency"]),
                                      ("daemon_cpu_ms", None, ["cpu_efficiency"]),
                                      ("daemon_cpu_ms", 1.5, ["cpu_efficiency"])):
            with self.subTest(field=field, missing=missing):
                self.measured()
                self.results["low"][0][field] = missing
                got = self.review()
                self.assertEqual(got["unmeasured"], names + ["gpu_efficiency", "retries"])
                self.assertIsNone(got["tiers"]["low"]["cpu"])

    def test_generated_count_is_the_basis_when_completion_is_absent(self):
        self.measured()
        for row in self.requests:
            row["tokens"] = {"prompt": None, "completion": None, "generated": 3}
        self.assertEqual(self.review()["flood"]["tokens"]["basis"], "generated")

    def test_unattributed_requests_carry_no_token_throughput(self):
        self.measured()
        self.requests[1].update(served_by_requested=False)
        self.assertEqual(self.review()["flood"]["tokens"]["tokens"], 15)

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
