"""Offline controls for arithmetic40 replay."""
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest

from d6_arithmetic import arithmetic40, rescore, review, score


def responses(tier):
    rows = []
    for i, (prompt, answer) in enumerate(arithmetic40() * 2):
        output = answer if tier == "high" else f"{answer} or 999999"
        rows.append(dict(prompt=prompt, output=output, ok=True, correct=score(output, answer), ms=i))
    return rows


class Replay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.data = dict(dataset="arithmetic40", tiers=[], measurements={})
        for name, char in (("low", "a"), ("high", "b")):
            tier = dict(id=name, sha256=char * 64)
            self.data["tiers"].append(tier)
            info = dict(tier=tier, model_sha256=tier["sha256"], quality_total=40, quality_correct=40,
                        quality_bps=10000, repeat_identical=True, requests_failed=0, stop=dict(exit=0),
                        median_inference_ms=39.5, p95_inference_ms=75)
            raw = json.dumps(dict(info, results=responses(name))).encode()
            (self.out / f"receipt-{name}.json").write_bytes(raw)
            self.data["measurements"][name] = dict(info, receipt_sha256=sha256(raw).hexdigest())

    def check(self):
        (self.out / "adaptive-native.json").write_bytes(json.dumps(self.data).encode())
        return review(self.out)

    def test_conflicting_answers_and_latency(self):
        result = self.check()
        self.assertTrue(result["exact_gain_both_passes"])
        self.assertEqual(result["low"]["original"], [40, 40])
        self.assertEqual(result["low"]["exact"], [0, 0])
        self.assertEqual(result["high"]["nearest_rank_ms"], dict(p50=39, p95=75, p99=79))
        self.assertNotIn("999999", json.dumps(result))

    def test_digest_checks_raw_bytes(self):
        path = self.out / "receipt-low.json"
        path.write_bytes(path.read_bytes()+b" ")
        with self.assertRaises(ValueError):
            self.check()

    def test_mismatched_summary(self):
        self.data["measurements"]["high"]["quality_correct"] = 39
        with self.assertRaises(ValueError):
            self.check()

    def test_bad_second_pass(self):
        for update in [dict(ms=True), dict(correct=False), dict(prompt="different"), dict(ok=False)]:
            rows = responses("high")
            rows[-1].update(update)
            with self.assertRaises(ValueError):
                rescore(rows)

    def test_short_run(self):
        with self.assertRaises(ValueError):
            rescore(responses("low")[:-1])
