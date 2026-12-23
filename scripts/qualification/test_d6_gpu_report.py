"""GPU section of the D6 report and its recheck rule, on synthetic receipts (#50, #137)."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import d6_gpu_report as gpu
import d6_recheck


def status(tier, at, outcome="loaded_unverified", target=None):
    return {"enabled": True, "current_tier": tier,
            "last_switch": {"to_tier": target or tier, "at_unix_ms": at, "outcome": outcome}}


def reply(tier):
    return {"ok": True, "output": tier + "-answer"}


def memory(t):
    return dict(t_ms=t, working_set_bytes=2 << 20, private_bytes=1024, job_found=True,
                job_peak_bytes="1024", job_limit_bytes=str(4 << 30))


def vram(t, used=800):
    if used is None:
        return {"t_ms": t, "available": False, "used_mib": None, "reason": "memory_not_reported"}
    return {"t_ms": t, "available": True, "used_mib": used, "reason": None}


def series(used=800):
    return {"status": "sampled", "samples": [vram(t, used) for t in range(500, 52000, 500)]}


class GpuReport(unittest.TestCase):
    """A receipt that screens CONSISTENT as a CPU run; each test changes one thing."""

    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        up, down = status("high", 5000), status("low", 10000)
        rollback = status("low", 15000, "rolled_back_unverified", "high")
        self.run = dict(
            upshift=up, downshift=down, high_answers=reply("high"), low_answers=reply("low"),
            stop={"exit": 0}, status_events=[dict(status=s) for s in (up, down, rollback)],
            tamper=dict(status=rollback, low_answers_after=reply("low"), restored_sha_ok=True),
            no_resident=dict(infer_low={"ok": False}, infer_high={"ok": False}, unload={"exit": 0},
                             requested_ms=20000, completed_ms=21000),
            requests=[dict(tier="high", ok=True, served_by_requested=True, error=None)],
            identity={"target": "cpu", "hardware": {"cpu": "verified_available", "cuda": "unknown"}})
        self.receipt = dict(run=self.run, n_gpu_layers=0, measurements={
            t: dict(fingerprint=reply(t)["output"], fingerprint_stable=True) for t in ("low", "high")})
        (self.out / "memory-adaptive.jsonl").write_text(
            "".join(json.dumps(memory(t)) + "\n" for t in range(0, 52000, 250)), encoding="utf-8")

    def screen(self):
        (self.out / "adaptive-native.json").write_text(json.dumps(self.receipt), encoding="utf-8")
        return d6_recheck.screen(self.out)

    def test_cpu_run_is_consistent_and_states_what_was_used(self):
        got = self.screen()
        self.assertEqual(got["screen"], "CONSISTENT")
        self.assertNotIn("vram_observed", got["checks"])
        self.assertEqual((got["gpu"]["n_gpu_layers"], got["gpu"]["selection_target"]), (0, "cpu"))
        self.assertEqual(got["gpu"]["vram"], {"status": "not_recorded", "samples": 0, "available": 0,
                                              "unavailable": {}})

    def test_older_receipt_reports_layers_not_recorded(self):
        del self.receipt["n_gpu_layers"]
        got = self.screen()
        self.assertEqual((got["screen"], got["gpu"]["n_gpu_layers"]), ("CONSISTENT", "not_recorded"))

    def test_detection_is_unknown_unless_the_profile_verified_it(self):
        for cuda in ("unknown", None, 1, True, "yes", "VERIFIED_AVAILABLE", ["verified_available"]):
            with self.subTest(cuda=cuda):
                self.run["identity"]["hardware"]["cuda"] = cuda
                got = self.screen()["gpu"]
                self.assertEqual((got["cuda_detection"], got["gpu_detected"]), ("unknown", False))
        for identity in (None, "text", {}, {"hardware": None}, {"hardware": "cuda"}):
            self.assertEqual(gpu.detection(identity), "unknown", identity)
        self.run["identity"]["hardware"]["cuda"] = "verified_unavailable"
        self.assertEqual(self.screen()["gpu"]["cuda_detection"], "verified_unavailable")
        self.run["identity"]["hardware"]["cuda"] = "verified_available"
        got = self.screen()["gpu"]
        self.assertEqual((got["cuda_detection"], got["gpu_detected"]), ("verified_available", True))

    def test_gpu_layers_do_not_make_detection_known(self):
        self.receipt["n_gpu_layers"] = 35
        self.run["vram"] = series()
        got = self.screen()["gpu"]
        self.assertEqual((got["n_gpu_layers"], got["cuda_detection"], got["gpu_detected"]),
                         (35, "unknown", False))

    def test_gpu_run_without_vram_series_is_not_consistent(self):
        self.receipt["n_gpu_layers"] = 35
        for value in (None, {"status": "not_sampled", "reason": "n_gpu_layers=0", "samples": []},
                      {"status": "sampled", "samples": []}, series(None)):
            with self.subTest(value=value and value["status"]):
                self.run.pop("vram", None)
                if value is not None:
                    self.run["vram"] = value
                got = self.screen()
                self.assertEqual((got["screen"], got["checks"]["vram_observed"]), ("REVIEW", False))
                self.assertEqual({s["gpu_pressure"] for s in got["gpu"]["switches"]}, {"no_vram_samples"})
                self.assertIsNone(got["gpu"]["after_unload_mib"])

    def test_a_reading_about_every_second_still_covers_each_switch(self):
        # The Windows counter gives one reading per second at best; phase must not matter.
        self.receipt["n_gpu_layers"] = 35
        for phase in range(0, 1300, 100):
            with self.subTest(phase=phase):
                self.run["vram"] = {"status": "sampled", "samples": [
                    vram(t) for t in range(phase, 52000, 1300)]}
                got = self.screen()
                self.assertEqual((got["screen"], got["checks"]["vram_observed"]), ("CONSISTENT", True))

    def test_gpu_run_with_vram_series_reports_each_switch(self):
        self.receipt["n_gpu_layers"] = 35
        self.run["vram"] = {"status": "sampled", "samples": [
            vram(t, 600 if t < 5000 else 1900 if t < 10000 else 700 if t < 21000 else 300)
            for t in range(500, 52000, 500)]}
        got = self.screen()
        self.assertEqual((got["screen"], got["checks"]["vram_observed"]), ("CONSISTENT", True))
        first, second, third = got["gpu"]["switches"]
        self.assertEqual((first["before_mib"], first["peak_after_mib"], first["final_mib"]), (600, 1900, 1900))
        self.assertEqual((second["before_mib"], second["final_mib"]), (1900, 700))
        self.assertEqual((third["to_tier"], third["before_mib"], third["final_mib"]), ("high", 700, 700))
        self.assertEqual(got["gpu"]["after_unload_mib"], 300)
        self.assertEqual({s["gpu_pressure"] for s in got["gpu"]["switches"]}, {"not_established"})
        self.assertNotIn('"attributed"', json.dumps(got["gpu"]))

    def test_unavailable_samples_are_counted_by_reason_and_never_read_as_zero(self):
        self.receipt["n_gpu_layers"] = 35
        self.run["vram"] = series()
        for row in self.run["vram"]["samples"]:
            if 14000 <= row["t_ms"] <= 17500:
                row.update(vram(row["t_ms"], None))
        got = self.screen()
        self.assertEqual(got["gpu"]["vram"]["unavailable"], {"memory_not_reported": 8})
        self.assertEqual(got["gpu"]["switches"][2]["gpu_pressure"], "no_vram_samples")
        self.assertNotIn("before_mib", got["gpu"]["switches"][2])
        self.assertEqual(got["screen"], "REVIEW")

    def test_last_switch_series_stops_at_the_unload_request(self):
        rows = [vram(t, 700 if t < 20000 else 300) for t in range(500, 52000, 500)]
        got = gpu.per_switch(rows, [{"at_unix_ms": 15000, "to_tier": "high"}], 20000)[0]
        self.assertEqual((got["final_mib"], got["samples_after"]), (700, 10))

    def test_one_switch_without_samples_fails_the_whole_check(self):
        self.receipt["n_gpu_layers"] = 35
        self.run["vram"] = {"status": "sampled", "samples": [vram(t) for t in range(8000, 52000, 500)]}
        got = self.screen()
        self.assertEqual([s["vram"] for s in got["gpu"]["switches"]], ["unavailable", "sampled", "sampled"])
        self.assertFalse(got["checks"]["vram_observed"])

    def test_malformed_gpu_evidence_is_refused(self):
        bad_vram = ["text", {"status": "sampled"}, {"status": "other", "samples": []},
                    {"status": "sampled", "samples": ["x"]},
                    {"status": "sampled", "samples": [{"t_ms": 1.5, "available": True, "used_mib": 1}]},
                    {"status": "sampled", "samples": [{"t_ms": 1, "available": 1, "used_mib": 1}]},
                    {"status": "sampled", "samples": [{"t_ms": 1, "available": True, "used_mib": None}]},
                    {"status": "sampled", "samples": [{"t_ms": 1, "available": True, "used_mib": True}]},
                    {"status": "sampled", "samples": [{"t_ms": 1, "available": True, "used_mib": -1}]},
                    {"status": "sampled", "samples": [{"t_ms": 1, "available": False, "used_mib": 0}]}]
        for value in bad_vram:
            with self.subTest(vram=value), self.assertRaises(ValueError):
                self.run["vram"] = value
                self.screen()
        del self.run["vram"]
        for layers in (True, -1, "35", 1.0, None):
            with self.subTest(layers=layers), self.assertRaises(ValueError):
                self.receipt["n_gpu_layers"] = layers
                self.screen()

    def test_malformed_status_event_still_blocks_a_gpu_run(self):
        self.receipt["n_gpu_layers"] = 35
        self.run["vram"] = series()
        self.assertEqual(self.screen()["screen"], "CONSISTENT")
        self.run["status_events"].append({"status": {"last_switch": {"to_tier": "high"}}})
        got = self.screen()
        self.assertEqual((got["screen"], got["checks"]["status_events_wellformed"]), ("REVIEW", False))


if __name__ == "__main__":
    unittest.main()
