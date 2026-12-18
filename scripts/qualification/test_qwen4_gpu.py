import json
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

import qwen4_functional as journey
import qwen4_gpu as gpu


class ReclamationTests(unittest.TestCase):
    def test_invalid_devices(self):
        for row in ["", "GPU-aa, N/A, 10", "GPU-aa, 11, 10", "GPU-aa, 1, 10\nGPU-bb, 2, 10"]:
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, row)):
                self.assertIsNone(gpu.reading())
        for err in [FileNotFoundError(), subprocess.TimeoutExpired("probe", 5)]:
            with patch.object(subprocess, "run", side_effect=err):
                self.assertIsNone(gpu.reading())

    def test_device_change(self):
        meter = gpu.DeviceMemory({})
        with patch.object(gpu, "reading", side_effect=[("a", 100, 500), ("b", 100, 500)]):
            self.assertEqual(meter.sample("first"), 100)
            self.assertIsNone(meter.sample("last"))

    def simulate(self, change=None, forced=False, final=1000):
        with tempfile.TemporaryDirectory() as tmp:
            receipt = Path(tmp) / "receipt"
            log = Path(tmp) / "log"
            log.touch()

            def steps(run, plan, report):
                report["steps"] = {name: "PASS" for name, _ in plan}
                run.r["shutdowns"] = [dict(exit=0, forced_kill=False), dict(exit=0, forced_kill=forced)]
                samples = run.gpu.report["samples"]
                samples.update(after_generate=[12500], after_restart=[13000],
                               unload=[1512]*3, between_daemons=[1000]*3)
                if change:
                    samples.update(change)

            binary = Path(tmp) / "gg-core-cli.exe"
            for name in ("gg-core-cli.exe", "cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"):
                (Path(tmp) / name).write_bytes(b"fixture")
            with patch.object(journey, "run_steps", steps), patch.object(gpu.time, "sleep"), \
                    patch.object(gpu, "reading", side_effect=[("a", n, 16384) for n in [1000]*3 + [final]*3]), redirect_stdout(StringIO()):
                code = journey.main(["--binary", str(binary), "--model", "fixture", "--receipt",
                                     str(receipt), "--daemon-log", str(log)])
            data = json.loads(receipt.read_text())
            self.assertEqual(data["verdict"], "FAIL" if code else "PASS")
            return data["gpu_reclamation"]["failures"]

    def test_threshold_and_shutdown(self):
        self.assertEqual(self.simulate(), [])
        self.assertIn("after_stop-above-baseline", self.simulate(final=1513))
        self.assertIn("unclean-or-missing-shutdown", self.simulate(forced=True))

    def test_rebound_missing_and_unattributable(self):
        for change in [dict(unload=[1000, 1513, 1000]), dict(between_daemons=[None]*3),
                       dict(after_generate=[1000]), dict(before_serve=[1000, 1000, 2000]),
                       dict(after_restart=[None]), dict(unload=[1]*3)]:
            with self.subTest(change=change):
                self.assertTrue(self.simulate(change))
