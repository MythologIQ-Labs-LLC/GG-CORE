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


class ReceiptTests(unittest.TestCase):
    def setUp(self):
        import contextlib
        import io
        import tempfile
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        stack.enter_context(contextlib.redirect_stderr(io.StringIO()))
        stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
        self.runner = stack.enter_context(patch.object(perf, "Run"))
        self.runner.return_value.r = {"loads": [], "shutdowns": [{"exit": 0, "forced_kill": False}]}
        for name, value in (("client_env", {}), ("gpu_used_mib", 1), ("budget", {}),
                            ("one_rep", dict(ttft_s=1, decode_tok_s=2, long_ttft_s=3, prefill_tok_s=4))):
            stack.enter_context(patch.object(perf, name, return_value=value))
        stack.enter_context(patch.object(perf.time, "sleep"))

    def invoke(self, out="out", log="log", reps="1"):
        return perf.main(["--binary", "cli", "--model", "fixture", "--reps", reps,
                          "--out", str(self.root / out), "--daemon-log", str(self.root / log)])

    def test_existing_or_shared_files(self):
        existing = self.root / "prior"
        existing.write_bytes(b"keep")
        for out, log in (("prior", "log"), ("out", "prior"), ("same", "same")):
            with self.subTest(out=out), self.assertRaises(SystemExit):
                self.invoke(out, log)
        self.assertEqual(existing.read_bytes(), b"keep")
        self.runner.assert_not_called()

    def test_empty_run(self):
        with self.assertRaises(SystemExit):
            self.invoke(reps="0")
        self.runner.assert_not_called()

    def test_shutdown_required(self):
        for i, stops in enumerate(([], [{"exit": 0, "forced_kill": True}],
                                   [{"exit": 1, "forced_kill": False}])):
            self.runner.return_value.r["shutdowns"] = stops
            with self.subTest(i=i):
                self.assertEqual(self.invoke(str(i), f"log{i}"), 1)
                self.assertEqual(perf.json.loads((self.root / str(i)).read_text())["verdict"], "FAIL")

    def test_clean_run(self):
        self.assertEqual(self.invoke(), 0)
        self.assertEqual(perf.json.loads((self.root / "out").read_text())["verdict"], "PASS")

    def test_interrupted_sample(self):
        with patch.object(perf, "one_rep", side_effect=perf.cli.JourneyError("perf-stream-timeout")):
            self.assertEqual(self.invoke(), 1)
        self.runner.return_value.stop.assert_called_once()
        self.assertEqual(perf.json.loads((self.root / "out").read_text())["runner_error"], "perf-stream-timeout")
        self.assertEqual(perf.json.loads((self.root / "out").read_text())["verdict"], "FAIL")
