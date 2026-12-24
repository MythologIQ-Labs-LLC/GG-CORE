import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import qwen4_endurance as soak
from qwen4_gpu import DeviceMemory


class EnduranceTests(unittest.TestCase):
    def test_layout_and_partial_copy(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            first = root / "bin" / soak.MODEL
            first.parent.mkdir(parents=True)
            spec = {"size_bytes": 3, "shards": [{"file": "second", "size_bytes": 1}]}
            manifest = root / "fixture"
            manifest.write_text(json.dumps(spec))
            Path(str(first) + ".manifest.json").write_text(json.dumps(spec))
            first.write_bytes(b"abc")
            (first.parent / "second").write_bytes(b"a")
            for name in ("gg-core-cli.exe", "cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"):
                (root / "bin" / name).write_bytes(b"x")
            self.assertEqual(soak.inspect_package(root, manifest), [])
            first.write_bytes(b"x")
            self.assertIn("expected=3,actual=1", soak.inspect_package(root, manifest)[0])

    def test_noisy_growth(self):
        self.assertTrue(soak.trend([20, 10, 12, 11, 20, 19, 21])["higher_final_window"])
        self.assertFalse(soak.trend([30, 10, 12, 11, 10, 12, 11])["higher_final_window"])

    def simulate(self, count=5, grow=False, forced=False, reload_code=0, final=1000, daemon=None, progress=None):
        run = Mock()
        run.r = {"memory": {}, "daemon_gpu_mib": daemon or {"loaded": None, "after_unload": None}}
        run.unload.side_effect = lambda: run.r.update(
            daemon_gpu_mib=daemon or {"loaded": None, "after_unload": None})
        run.gpu = DeviceMemory(run.r)
        run.ask.return_value = dict(output="secret answer", completion_tokens=2, finish_reason="stop")
        run.stop.side_effect = lambda: run.r.update(shutdowns=[dict(exit=0, forced_kill=forced)])

        def sample(label):
            i = int(label.split("_")[1])
            run.r["memory"][label] = {"daemon_working_set_mib": 128 + i * int(grow == "rss"),
                                      "daemon_private_mib": (grow[i] if isinstance(grow, list)
                                                             else 96 + i * int(grow == "private"))}
        run.sample.side_effect = sample
        values = [1000]*3 + ([9000]*3 + [1100]*3)*count + [final]*3
        self.report = {"planned_cycles": count, "cli_sha256": "a" * 64}
        with patch("qwen4_gpu.reading", side_effect=[("gpu", n, 16384) for n in values]), \
                patch.object(soak.time, "sleep"), patch.object(soak.cli, "wait_ready"), \
                patch.object(soak.cli, "invoke", return_value=Mock(returncode=reload_code)) as reload:
            try:
                result = soak.exercise(run, count, 5, self.report, progress)
            finally:
                run.stop.assert_called_once()
            self.assertEqual(reload.call_count, count - 1)
            self.assertEqual(run.unload.call_count, count)
            self.assertEqual(run.ask.call_count, count * 5)
            self.assertNotIn("secret", json.dumps(self.report))
            return result

    def test_short_run_private_memory_step(self):
        self.assertEqual(self.simulate(grow=[96, 96, 96, 160, 160]), "REVIEW")
        self.assertEqual(self.report["review_reasons"], ["loaded_private_mib", "unloaded_private_mib"])
        self.assertEqual(self.simulate(grow=[96, 96, 96, 160, 96]), "PASS")
        self.assertEqual(self.simulate(grow=[96, 160, 160, 160, 160]), "PASS")
        self.assertEqual(self.simulate(grow=[96, 96, 96, 100, 160, 160], count=6), "REVIEW")

    def test_interruption_after_first_cycle(self):
        with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as progress:
            with self.assertRaises(soak.cli.JourneyError):
                self.simulate(progress=progress, reload_code=1)
            progress.seek(0)
            events = [json.loads(line) for line in progress]
        self.assertEqual([e["stage"] for e in events], ["baseline", "cycle-complete"])
        self.assertEqual(events[-1]["cycle"]["requests_completed"], 5)
        self.assertNotIn("verdict", events[-1])
        self.assertNotIn("secret", json.dumps(events))

    def test_failed_unload_preserves_only_current_readings(self):
        run = Mock()
        run.r = {"daemon_gpu_mib": {"loaded": 9000}, "gpu_held_after_unload_mib": 0}

        def fail():
            run.r["unload_exit"] = 1
            raise soak.cli.JourneyError("unload-failed")
        run.unload.side_effect = fail
        row = {}
        with self.assertRaises(soak.cli.JourneyError):
            soak.unload_with_evidence(run, row)
        self.assertEqual(row["unload_evidence"], {"unload_exit": 1})

    def test_review_reasons(self):
        self.assertEqual(self.simulate(grow="private"), "REVIEW")
        self.assertEqual(self.report["review_reasons"], ["loaded_private_mib", "unloaded_private_mib"])

    def test_hundred_cycles(self):
        self.assertEqual(self.simulate(count=100), "PASS")

    def test_attribution(self):
        observed = {"loaded": 3146, "after_unload": 250}
        self.assertEqual(self.simulate(daemon=observed), "PASS")
        self.assertEqual(self.report["cycles"][0]["unloaded"]["gpu_mib"], 250)
        self.assertEqual(self.simulate(daemon=observed, final=2200), "REVIEW")
        with self.assertRaises(soak.cli.JourneyError):
            self.simulate(daemon={"loaded": 3146, "after_unload": 513})

    def test_growth(self):
        for kind in ("rss", "private"):
            with self.subTest(kind=kind):
                self.assertEqual(self.simulate(grow=kind), "REVIEW")
                self.assertIn("unloaded_private_mib", self.report["trends"])

    def test_failure_stage(self):
        for options, stage in [({"forced": True}, "shutdown"), ({"reload_code": 1}, "load"),
                               ({"final": 1513}, "shutdown")]:
            with self.subTest(options=options):
                with self.assertRaises(soak.cli.JourneyError):
                    self.simulate(**options)
                self.assertEqual(self.report["stage"], stage)

    def test_missing_package_receipt_and_no_launch(self):
        import contextlib
        import io
        import sys
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root / "manifest"
            manifest.write_text(json.dumps({"size_bytes": 3, "shards": [{"file": "second", "size_bytes": 2}]}))
            receipt = root / "result.json"
            argv = ["probe", str(root / "package"), "--receipt", str(receipt), "--run"]
            with patch.object(soak, "MANIFEST", manifest), patch.object(sys, "argv", argv), \
                    patch.object(soak, "Run") as launcher, contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(soak.main(), 1)
                launcher.assert_not_called()
                self.assertEqual(json.loads(receipt.read_text())["error"], "package-incomplete")
                with self.assertRaises(FileExistsError):
                    soak.main()


class FailureClassTests(unittest.TestCase):
    def test_classes(self):
        for text, expected in (("error: deadline_exceeded after 120000 ms", "deadline"),
                               ("request timed out", "deadline"), ("queue full", "admission"),
                               ("cannot connect to pipe", "ipc"), ("something else", "other"), ("", "other")):
            self.assertEqual(soak.failure_class(text), expected)

    def test_failed_request_is_recorded_without_text(self):
        run = Mock()
        run.ask.side_effect = soak.cli.JourneyError("infer-exit-1:secret prompt text deadline exceeded")
        row = {}
        with self.assertRaises(soak.cli.JourneyError):
            soak.timed_ask(run, row, 2)
        self.assertEqual(row["failed_request"]["class"], "deadline")
        self.assertEqual(row["failed_request"]["code"], "infer-exit-1")
        self.assertNotIn("secret", json.dumps(row))
