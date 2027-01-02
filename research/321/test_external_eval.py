"""Model-free collection-to-score exchange regressions using the actual collector."""
import copy
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import collection_receipts as receipts
import external_eval as e
import paired_collect as collector
import paired_custody as c
from test_paired_collect import Peer, endpoint_for_test, inputs


def rawpin(obj):
    raw = c.canonical(obj)
    return raw, c.hash_bytes(raw)


@unittest.skipUnless(hasattr(socket, "AF_UNIX"), "requires synthetic socketpair")
class ExternalTests(unittest.TestCase):
    def collect(self, fault=None, reps=1):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "collection"
        self.data = inputs(reps=reps)
        endpoint = self.root / "peer.sock"
        with Peer(endpoint, self.data, fault):
            collector.collect(*self.data, endpoint_for_test(endpoint), self.out, Peer.token)
        self.pin = c.hash_bytes((self.out / receipts.INDEX).read_bytes())
        self.args = (*self.data, self.out, self.pin, "a"*64)
        return e.prepare(*self.args)

    def artifacts(self, built, classification="SYNTHETIC_TEST_FIXTURE"):
        handoff = built[0]
        manifest = {"schema": e.MANIFEST, "classification": classification, "rubric_sha256": e.RUBRIC_SHA,
                    "evaluator_source_sha256": "b"*64, "configuration_sha256": "c"*64}
        scores = {"schema": e.SCORES, "handoff_sha256": rawpin(handoff)[1],
                  "evaluator_manifest_sha256": rawpin(manifest)[1], "rubric_sha256": e.RUBRIC_SHA,
                  "verdicts": [{"evaluation_id": i["evaluation_id"], "verdict": "correct"}
                               for i in handoff["items"]]}
        return handoff, manifest, scores

    def check(self, built, artifacts):
        return e.check(*built, *(v for obj in artifacts for v in rawpin(obj)))

    def test_complete_and_blinded(self):
        built = self.collect(reps=2)
        handoff, slots, _ = built
        self.assertEqual(set(handoff), {"schema", "panel_kind", "rubric_sha256", "items"})
        self.assertEqual(len(handoff["items"]), 16)
        for item in handoff["items"]:
            self.assertEqual(set(item), {"evaluation_id", "expected_number", "observed_number", "response_kind"})
            self.assertTrue(c.integer(item["expected_number"], 11, 998))
        self.assertEqual([i["evaluation_id"] for i in handoff["items"]],
                         sorted(i["evaluation_id"] for i in handoff["items"]))
        self.assertFalse(any(cell["tag"] in c.canonical(handoff).decode() for cell, _, _ in slots))
        self.assertNotIn(Peer.token, c.canonical(handoff).decode())
        self.assertEqual(e.prepare(*self.args)[0], handoff)
        self.assertNotEqual(e.prepare(*self.args[:-1], "d"*64)[0], handoff)
        report = self.check(built, self.artifacts(built))
        self.assertEqual(report["score_coverage"], "COMPLETE")
        for group in report["by_arm_cache"].values():
            self.assertEqual(group["scheduled"], 4)
            self.assertEqual(group["correct"], 4)
        self.assertEqual(report["paired"]["cold"]["repetitions"]["both_correct"], 4)
        self.assertEqual(report["paired"]["cold"]["all_repetitions_per_case"]["both_correct"], 2)
        self.assertEqual(report["status"], "HOLD")
        self.assertFalse(report["evidence_attested"])
        self.assertFalse(report["release_authorized"])

    def test_missing_and_abstention_preserve_denominator(self):
        built = self.collect()
        artifacts = self.artifacts(built)
        artifacts[2]["verdicts"].pop()
        artifacts[2]["verdicts"][0]["verdict"] = "unscored"
        report = self.check(built, artifacts)
        self.assertEqual(report["score_coverage"], "INCOMPLETE")
        groups = report["by_arm_cache"].values()
        self.assertEqual(sum(g["scheduled"] for g in groups), 8)
        self.assertEqual(sum(g["missing"] for g in groups), 1)
        self.assertEqual(sum(g["unscored"] for g in groups), 1)
        self.assertGreater(sum(v["repetitions"]["unmatched"] for v in report["paired"].values()), 0)

    def test_reject_duplicate_unknown_contradiction_and_wrong_bindings(self):
        built = self.collect()
        for fault in ("duplicate", "unknown", "contradiction", "handoff", "manifest", "rubric", "classification"):
            with self.subTest(fault=fault):
                h, m, s = copy.deepcopy(self.artifacts(built))
                if fault == "duplicate":
                    s["verdicts"][1] = s["verdicts"][0]
                elif fault == "unknown":
                    s["verdicts"][0]["evaluation_id"] = "f"*64
                elif fault == "contradiction":
                    s["verdicts"][0]["verdict"] = "incorrect"
                elif fault == "handoff":
                    s["handoff_sha256"] = "f"*64
                elif fault == "manifest":
                    s["evaluator_manifest_sha256"] = "f"*64
                elif fault == "rubric":
                    s["rubric_sha256"] = "f"*64
                else:
                    m["classification"] = "INDEPENDENTLY_ATTESTED"
                    s["evaluator_manifest_sha256"] = rawpin(m)[1]
                with self.assertRaises(ValueError):
                    self.check(built, (h, m, s))

    def test_cannot_substitute_rehashed_handoff_or_stale_salt(self):
        built = self.collect()
        h, m, s = copy.deepcopy(self.artifacts(built))
        h["items"][0]["expected_number"] = 11 if h["items"][0]["expected_number"] != 11 else 12
        s["handoff_sha256"] = rawpin(h)[1]
        with self.assertRaises(ValueError):
            self.check(built, (h, m, s))
        with self.assertRaises(ValueError):
            self.check(e.prepare(*self.args[:-1], "d"*64), self.artifacts(built))

    def test_failed_and_context_mismatched_cells_never_exported(self):
        for fault, expected in (("auth", "NOT_COLLECTED"), ("count", "CONTEXT_MISMATCH"), ("cancel", "FAILED")):
            with self.subTest(fault=fault):
                built = self.collect(fault)
                self.assertEqual(built[0]["items"], [])
                self.assertEqual(built[1][0][1], expected)
                report = self.check(built, self.artifacts(built))
                self.assertEqual(report["score_coverage"], "INCOMPLETE")
                self.assertEqual(report["scheduled_cells"], 8)

    def test_length_limited_and_incorrect_answer_classes(self):
        for fault, kind in (("incorrect", "NUMBER"), ("non-numeric-answer", "NON_NUMERIC"),
                            ("out-of-domain-answer", "OUT_OF_DOMAIN"), ("length-answer", None)):
            with self.subTest(fault=fault):
                built = self.collect(fault)
                h, m, s = self.artifacts(built)
                if kind is None:
                    self.assertEqual(h["items"], [])
                    self.assertTrue(all(state == "LENGTH_LIMITED" for _, state, _ in built[1]))
                    self.assertEqual(self.check(built, (h, m, s))["score_coverage"], "INCOMPLETE")
                else:
                    self.assertEqual(len(h["items"]), 8)
                    for item in h["items"]:
                        self.assertEqual(item["response_kind"], kind)
                        if kind != "NUMBER":
                            self.assertIsNone(item["observed_number"])
                        else:
                            self.assertNotEqual(item["expected_number"], item["observed_number"])
                    with self.assertRaises(ValueError):
                        self.check(built, (h, m, s))
                    for row in s["verdicts"]:
                        row["verdict"] = "incorrect"
                    self.assertEqual(self.check(built, (h, m, s))["score_coverage"], "COMPLETE")
                    self.assertNotIn("867530901234", c.canonical(h).decode())
                    self.assertNotIn("private-looking", c.canonical(h).decode())

    def test_snapshot_once_and_external_declared_never_attested(self):
        built = self.collect()
        with patch.object(receipts, "snapshot", wraps=receipts.snapshot) as snap:
            again = e.prepare(*self.args)
            self.assertEqual(snap.call_count, 1)
        self.assertEqual(built, again)
        result = self.check(built, self.artifacts(built, "EXTERNAL_DECLARED"))
        self.assertEqual(result["external_comparator_receipt"], "SUPPLIED_NOT_INDEPENDENTLY_ATTESTED")
        self.assertEqual(result["external_comparator"], "NOT_INDEPENDENTLY_QUALIFIED")

    def test_cli_exact_raw_pins_and_exit_codes(self):
        built = self.collect()
        args = ["--collection", str(self.out), "--index-sha256", self.pin]
        for idx, name in enumerate(("panel", "profile", "plan", "settings")):
            obj, pin = self.data[2*idx:2*idx+2]
            path = self.root / (name + ".json")
            path.write_bytes(c.canonical(obj))
            args += ["--"+name, str(path), "--"+name+"-sha256", pin]
        salt = self.root / "salt"
        salt.write_bytes(b"a"*64)
        args += ["--blind-salt-file", str(salt), "--blind-salt-sha256", c.hash_bytes(salt.read_bytes())]
        def run(operation, more=()):
            return subprocess.run([sys.executable, str(Path(e.__file__)), operation, *args, *more],
                                  capture_output=True, check=False)
        exported = run("export")
        self.assertEqual(exported.returncode, 0, exported.stderr)
        self.assertEqual(exported.stdout, c.canonical(built[0]))
        artifacts = self.artifacts(built)
        def extra():
            out = []
            for name, obj in zip(("handoff", "manifest", "scores"), artifacts):
                path = self.root / (name + ".json")
                raw, pin = rawpin(obj)
                path.write_bytes(raw)
                out += ["--"+name, str(path), "--"+name+"-sha256", pin]
            return out
        self.assertEqual(run("check", extra()).returncode, 0)
        artifacts[2]["verdicts"].pop()
        args2 = extra()
        self.assertEqual(run("check", args2).returncode, 2)
        (self.root / "scores.json").write_bytes(b"{}")
        self.assertEqual(run("check", args2).returncode, 1)


if __name__ == "__main__":
    unittest.main()
