"""Failure receipts and missing telemetry on the development journey."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import qwen4_functional as journey
from qwen4_process import gpu_used_mib
from qwen4_stage import NAMES


class DeliveryFailures(unittest.TestCase):
    def test_unavailable_device(self):
        for error in [FileNotFoundError(), subprocess.TimeoutExpired("probe", 5)]:
            with patch("qwen4_gpu.subprocess.run", side_effect=error):
                self.assertIsNone(gpu_used_mib())
        for row, expected in [("GPU-abc, 42, 100", 42), ("GPU-abc, N/A, 100", None),
                              ("GPU-a, 1, 10\nGPU-b, 2, 10", None)]:
            with patch("qwen4_gpu.subprocess.run", return_value=subprocess.CompletedProcess([], 0, row)):
                self.assertEqual(gpu_used_mib(), expected)

    def simulate(self, failure):
        with tempfile.TemporaryDirectory() as temp, contextlib.redirect_stdout(io.StringIO()):
            root = Path(temp)
            for name in NAMES:
                (root / name).write_bytes(b"fixture")
            result = root / "result.json"
            log = root / "run.log"
            if failure == "log":
                log = root / "missing" / "run.log"

            def steps(run, plan, receipt):
                run.r["shutdowns"] = [dict(exit=0, forced_kill=False) for _ in range(2)]
                run.r["daemon_gpu_mib"] = {"loaded": 3146, "after_unload": 250}
                receipt["steps"] = {name: "PASS" for name, _ in plan}
                if failure == "journey":
                    raise OSError("sensitive details")

            with patch("qwen4_gpu.reading", return_value=None), patch.object(journey.time, "sleep"), \
                    patch.object(journey, "run_steps", steps), patch.object(journey.Run, "stop") as stop:
                if failure == "stop":
                    stop.side_effect = subprocess.TimeoutExpired("sensitive details", 60)
                code = journey.main(["--binary", str(root / NAMES[0]), "--model", "fixture",
                                     "--receipt", str(result), "--daemon-log", str(log)])
            data = json.loads(result.read_text())
            self.assertEqual(code, int(bool(failure)))
            self.assertEqual(data["verdict"], "FAIL" if failure else "PASS")
            self.assertNotIn("sensitive details", result.read_text())
            return data

    def test_process_attribution_without_device_total(self):
        self.assertIsNone(self.simulate(None)["memory"]["after_stop"]["gpu_used_mib"])

    def test_failed_step_does_not_echo_private_paths(self):
        from unittest.mock import Mock
        receipt = {"steps": {}}
        journey.run_steps(Mock(), [("serve", Mock(side_effect=PermissionError("private path")))], receipt)
        self.assertEqual(receipt["steps"]["serve"], "FAIL:PermissionError")

    def test_failed_stop(self):
        self.assertEqual(self.simulate("stop")["shutdown_error"], "TimeoutExpired")

    def test_failed_journey_preserves_results(self):
        result = self.simulate("journey")
        self.assertEqual(result["runner_error"], "OSError")
        self.assertEqual(result["steps"]["serve"], "PASS")
        self.assertIn("shutdowns", result)

    def test_log_failed(self):
        self.assertEqual(self.simulate("log")["phase"], "create-log")
