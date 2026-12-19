"""Real pipe and child lifecycle checks for the streamed benchmark."""
import subprocess
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import qwen4_perf as perf


class StreamTimingTests(unittest.TestCase):
    def measure(self, code, sample=None):
        run = SimpleNamespace(binary=Path(sys.executable), env=None, id="test",
                              daemon=SimpleNamespace(pid=1))
        spawn = subprocess.Popen

        def child(args, **kwargs):
            self.proc = spawn([sys.executable, "-c", code], **kwargs)
            return self.proc

        with patch.object(perf.subprocess, "Popen", child), \
                patch.object(perf, "process_sample", side_effect=sample, return_value=1), \
                patch.object(perf, "gpu_used_mib", return_value=2), \
                patch.object(perf, "STREAM_TIMEOUT_S", 1, create=True):
            return perf.stream_timing(run, [], 1)

    def test_stall_before_and_after_first_byte(self):
        for prefix in ("", "print('x', flush=True); "):
            with self.subTest(prefix=prefix):
                with self.assertRaisesRegex(perf.cli.JourneyError, "perf-stream-timeout"):
                    self.measure(prefix + "import time; time.sleep(2)")
                self.assertIsNotNone(self.proc.returncode)
                self.assertTrue(self.proc.stdout.closed)

    def test_sample_failure_reaps_child(self):
        with self.assertRaisesRegex(RuntimeError, "sample"):
            self.measure("print('x', flush=True); import time; time.sleep(2)",
                         RuntimeError("sample"))
        self.assertIsNotNone(self.proc.returncode)
        self.assertTrue(self.proc.stdout.closed)

    def test_success_and_empty_output(self):
        first, total, metrics = self.measure("print('ok')")
        self.assertLessEqual(first, total)
        self.assertEqual(metrics, (1, 2))
        with self.assertRaisesRegex(perf.cli.JourneyError, "perf-stream-failed"):
            self.measure("pass")
