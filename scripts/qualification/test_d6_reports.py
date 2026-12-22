"""Synthetic controls for the read-only D6 evidence checks."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import adaptive_native_report as adaptive
import cold_switch_report as cold


def status(tier, at, outcome="loaded_unverified", target=None):
    return {"enabled": True, "current_tier": tier,
            "last_switch": {"to_tier": target or tier, "at_unix_ms": at, "outcome": outcome}}


def reply(tier):
    return {"ok": True, "output": tier + "-private"}


def sample(t):
    return dict(t_ms=t, working_set_bytes=2 << 20, private_bytes=1024, job_found=True,
                job_peak_bytes="1024", job_limit_bytes=str(4 << 30))


class Reports(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.up, self.down = status("high", 5000), status("low", 10000)
        self.rollback = status("low", 15000, "rolled_back_unverified", "high")
        self.run = dict(upshift=self.up, downshift=self.down, high_answers=reply("high"),
                        low_answers=reply("low"), stop={"exit": 0},
                        status_events=[dict(status=s) for s in (self.up, self.down, self.rollback)],
                        tamper=dict(status=self.rollback, low_answers_after=reply("low"), restored_sha_ok=True),
                        no_resident=dict(infer_low={"ok": False}, infer_high={"ok": False}),
                        requests=[])
        self.models = {t: dict(fingerprint=reply(t)["output"], fingerprint_stable=True)
                       for t in ("low", "high")}
        (self.out / "memory-adaptive.jsonl").write_text(
            "".join(json.dumps(sample(t))+"\n" for t in range(0, 22000, 250)), encoding="utf-8")

    def report(self):
        return adaptive.summarise_run(self.out, dict(run=self.run, measurements=self.models))

    def test_only_fresh_rollback_inside_tamper_window(self):
        from adaptive_native import rollback_in_window
        def check(*states, baseline=None):
            events = [dict(status=s, t_ms=16000) for s in states]
            return rollback_in_window(baseline or self.down, events, 14000, 17000)

        self.assertEqual(check(self.down, self.rollback, self.rollback), self.rollback)
        self.assertIsNone(check())
        self.assertIsNone(check(self.rollback, baseline=self.rollback))
        for bad in [None, self.up, status("low", 14500, "refused", "high"),
                    status("low", 14500, "rolled_back_unverified", "high"),
                    status("low", 14000, "rolled_back_unverified", "high"),
                    status("low", 13999, "rolled_back_unverified", "high"),
                    status("low", 16001, "rolled_back_unverified", "high")]:
            with self.subTest(bad=bad):
                self.assertIsNone(check(bad, self.rollback))

    def test_cause_code_comes_only_from_the_accepted_rollback(self):
        from adaptive_native import rollback_in_window
        coded = dict(self.rollback, last_switch_cause="target_hash_mismatch")
        other = dict(self.rollback, last_switch_cause="unknown")
        events = lambda *states: [dict(status=x, t_ms=16000) for x in states]
        self.assertEqual(rollback_in_window(self.down, events(coded, coded), 14000, 17000), coded)
        self.assertIsNone(rollback_in_window(self.down, events(coded, other), 14000, 17000))
        self.assertIsNone(rollback_in_window(self.down, events(self.rollback, coded), 14000, 17000))
        self.run["tamper"].update(target_ready_ms=14000, observation_end_ms=17000)
        for status_, code, want in [(coded, "target_hash_mismatch", (True, True)),
                                    (other, "target_hash_mismatch", (False, False)),
                                    (self.rollback, "target_hash_mismatch", (False, False)),
                                    (dict(coded, last_switch=dict(coded["last_switch"], outcome="refused")),
                                     "target_hash_mismatch", (False, False)),
                                    (other, "unknown", (False, True)),
                                    (self.rollback, None, (False, False)),
                                    (coded, "a_future_code", (False, False)),
                                    (None, "target_hash_mismatch", (False, False))]:
            with self.subTest(code=code, status=status_ is not None):
                self.run["status_events"][-1] = dict(status=status_, t_ms=16000)
                self.run["tamper"].update(status=status_, cause_code=code)
                got = self.report()["attribution"]
                self.assertEqual((got["target_hash_mismatch"], got["daemon_reported"]), want)
                self.assertNotIn("attribution", self.report()["checks"])

    def test_cause_requires_matching_poll_inside_window(self):
        coded = dict(self.rollback, last_switch_cause="target_hash_mismatch")
        self.run["tamper"].update(status=coded, cause_code="target_hash_mismatch",
                                  target_ready_ms=14000, observation_end_ms=17000)
        for snapshot, at in [(self.rollback, 16000), (coded, 18000), (coded, 14000)]:
            self.run["status_events"][-1] = dict(status=snapshot, t_ms=at)
            self.assertFalse(self.report()["attribution"]["daemon_reported"])

    def test_malformed_rollback_snapshot_is_unknown_not_an_error(self):
        good = status("low", 16000, "rolled_back_unverified", "high")
        good["last_switch_cause"] = "target_hash_mismatch"
        base = dict(cause_code="target_hash_mismatch", target_ready_ms=14000, observation_end_ms=17000)
        ok = adaptive.attribution(dict(base, status=good), True, [dict(status=good, t_ms=16500)])
        self.assertTrue(ok["target_hash_mismatch"])
        for last in ({"to_tier": "high"}, None, [], {"at_unix_ms": "16000"},
                     {"at_unix_ms": 16000.0}, {"at_unix_ms": True}):
            snap = dict(good, last_switch=last)
            got = adaptive.attribution(dict(base, status=snap), True, [dict(status=snap, t_ms=16500)])
            self.assertEqual(got, {"cause_code": "unknown", "daemon_reported": False,
                                   "target_hash_mismatch": False}, last)
        for snap, events in (("bad", []), (good, [None, "x"])):
            got = adaptive.attribution(dict(base, status=snap), True, events)
            self.assertFalse(got["daemon_reported"])

    def test_ordered_recovery(self):
        checks = self.report()["checks"]
        self.assertTrue(checks["upshift_low_to_high"])
        self.assertTrue(checks["downshift_high_to_low"])
        self.assertTrue(checks["tampered_target_not_adopted"])
        self.assertTrue(checks["low_serves_after_tamper"])

    def test_stale_or_failed_rollback_is_not_recovery(self):
        for value in (self.down, status("low", 500, "rolled_back_unverified", "high"),
                      status("low", 15000, "rollback_failed", "high")):
            self.run["tamper"]["status"] = value
            self.assertFalse(self.report()["checks"]["tampered_target_not_adopted"])

    def test_failed_downshift_is_not_a_transition(self):
        self.down["last_switch"]["outcome"] = "refused"
        self.assertFalse(self.report()["checks"]["downshift_high_to_low"])

    def test_wrong_or_indistinguishable_tier(self):
        self.run["tamper"]["low_answers_after"] = reply("high")
        self.assertFalse(self.report()["checks"]["low_serves_after_tamper"])
        self.models["low"]["fingerprint"] = self.models["high"]["fingerprint"]
        self.assertFalse(self.report()["checks"]["upshift_low_to_high"])

    def test_next_attempt_excluded_from_reclamation(self):
        self.assertLess(self.report()["reclamation"][0]["series_mib"][-1][0], 5000)

    def test_inconsistent_job_samples_are_unknown(self):
        for change in (dict(job_found=False), dict(job_peak_bytes=""), dict(job_limit_bytes="0"),
                       dict(job_peak_bytes="-1"), dict(job_peak_bytes=True)):
            with self.subTest(change=change):
                self.assertIsNone(adaptive.job([sample(1), dict(sample(2), **change)])["peak_within_limit"])

    def test_over_limit_is_still_a_failure(self):
        rows = [dict(sample(1), job_peak_bytes=str(5 << 30))]
        self.assertFalse(adaptive.job(rows)["peak_within_limit"])

    def test_empty_or_partial_round_trip_rejected(self):
        for switches in ([], [{"from": "low", "to": "high"}]):
            with self.assertRaisesRegex(ValueError, "round trip"):
                cold.summarise(self.out, {"switches": switches})

    def test_no_empty_fingerprint(self):
        self.assertIsNone(cold.served_by("", {"low": {"short": "", "long": "ok"}}))

    def recheck(self, extra=""):
        import subprocess
        import sys
        receipt = self.out / "adaptive-native.json"
        receipt.write_text(json.dumps(dict(run=self.run, measurements=self.models))[:-1]+extra+"}", encoding="utf-8")
        before = {p: p.read_bytes() for p in self.out.iterdir()}
        proc = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("d6_recheck.py")), str(self.out)],
                              capture_output=True, text=True)
        self.assertEqual(before, {p: p.read_bytes() for p in self.out.iterdir()})
        self.assertEqual(proc.stderr, "")
        self.assertNotIn("private", proc.stdout)
        result = json.loads(proc.stdout)
        self.assertEqual(proc.returncode, int(result["screen"] != "CONSISTENT"))
        return result["screen"]

    def test_redacted_read_only_recheck(self):
        self.run["no_resident"]["unload"] = {"exit": 0}
        self.assertEqual(self.recheck(), "REVIEW")
        self.run["requests"].append(dict(tier="high", ok=True, served_by_requested=True, error=None))
        self.assertEqual(self.recheck(), "REVIEW")
        self.run["no_resident"].update(requested_ms=20000, completed_ms=21000)
        self.assertEqual(self.recheck(), "REVIEW")
        with (self.out / "memory-adaptive.jsonl").open("a") as log:
            for t in range(22000, 52000, 250):
                print(json.dumps(sample(t)), file=log)
        self.assertEqual(self.recheck(), "CONSISTENT")
        for bad in ("text", {"status": "text"}, {"status": {"last_switch": {"to_tier": "high"}}},
                    {"status": {"last_switch": {"at_unix_ms": "12000", "to_tier": "high"}}}):
            self.run["status_events"].append(bad)
            self.assertNotEqual(self.recheck(), "CONSISTENT", bad)
            self.run["status_events"].pop()
        self.assertEqual(self.recheck(), "CONSISTENT")
        self.assertEqual(self.recheck(',"run":{}'), "INVALID")
        (self.out / "memory-adaptive.jsonl").write_bytes(b"")
        self.assertEqual(self.recheck(), "REVIEW")

    def test_missing_middle_or_reversed_window(self):
        from d6_recheck import unload_window
        rows = [sample(t) for t in range(21000, 51250, 250)]
        empty = dict(unload={"exit": 0}, requested_ms=20000, completed_ms=21000)
        self.assertTrue(unload_window(rows, empty, [15000]))
        self.assertFalse(unload_window(rows[:30]+rows[40:], empty, [15000]))
        self.assertFalse(unload_window(rows, empty, [21000]))
        empty["unload"]["exit"] = 1
        self.assertFalse(unload_window(rows, empty, [15000]))

    def test_cause_requires_matching_pair_inside_log_slice(self):
        from adaptive_native import rollback_diagnostic
        log = self.out / "daemon.log"
        log.write_bytes(b"private manifest declares sha256 aaa but the file hashes to bbb")
        self.assertEqual(rollback_diagnostic(log, 0, self.rollback, "aaa", "bbb"),
                         "model hash mismatch (daemon log)")
        for start, state, digest in [(10, self.rollback, "bbb"), (0, self.up, "bbb"), (0, self.rollback, "ccc")]:
            self.assertEqual(rollback_diagnostic(log, start, state, "aaa", digest), "unknown")

    def test_malformed_samples(self):
        for raw in (b'{"x":1,"x":2}', b'NaN', (json.dumps(sample(5))+"\n"+json.dumps(sample(4))).encode()):
            with self.assertRaises(ValueError):
                adaptive.parse_samples(raw)

    def test_complete_cold_trip_and_failed_target_probe(self):
        self.out.joinpath("memory-switch.jsonl").write_bytes(self.out.joinpath("memory-adaptive.jsonl").read_bytes())
        def step(src, dst, t):
            return {"from": src, "to": dst, "began_ms": t, "ms": 55, "exit": 0,
                    "fields": {"phase": "loaded_unverified"}, "in_flight": reply(src),
                    "after": {"to": reply(dst), "from": {"ok": False, "error": "unloaded"}}}
        result = dict(switches=[step("low", "high", 5000), step("high", "low", 10000)],
                      refs={t: {"short": reply(t)["output"], "long": t} for t in self.models},
                      drain_refusal=dict(began_ms=15000, fields=dict(phase="refused", operation_id="x"),
                                         low_after=reply("low"), in_flight=reply("low")),
                      failed_target={"from": "low", "began_ms": 18000, "fields": dict(phase="rolled_back_unverified"),
                                     "after": {"from": reply("low"), "to": {"ok": False}}},
                      no_resident={t: dict(ok=False) for t in self.models}, models=["a"], models_after=["a"],
                      stop=dict(exit=0), readiness=[])
        self.assertTrue(all(cold.summarise(self.out, result)["checks"].values()))
        result["switches"][0]["after"]["to"]["ok"] = False
        result["no_resident"] = {}
        checks = cold.summarise(self.out, result)["checks"]
        self.assertFalse(checks["target_serves_after_switch"])
        self.assertFalse(checks["no_resident_refuses"])

    def test_resident_series_uses_working_set_only(self):
        from d6_recheck import working_set
        rows = [sample(t) for t in range(0, 22000, 250)]
        result = working_set(rows, [5000, 10000])
        self.assertEqual(result[0]["settled_mib"], 2)
        self.assertLess(result[0]["series_mib"][-1][0], 5000)
        del rows[0]["working_set_bytes"]
        self.assertEqual(working_set(rows, [5000]), [])
