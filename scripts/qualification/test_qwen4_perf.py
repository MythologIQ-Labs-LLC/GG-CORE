"""Real pipe and child lifecycle checks for the streamed benchmark."""
import json
import os
import subprocess
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import qwen4_perf as perf


class StreamTimingTests(unittest.TestCase):
    def measure(self, code, sample=None):
        run = SimpleNamespace(binary=Path(sys.executable), env=dict(os.environ), id="test",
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
        first, total, metrics, counts = self.measure(
            "import os,sys; print('ok'); print('gg-core-stream:' + os.environ['GG_CORE_STREAM_RECEIPT']"
            """ + ':{"prompt_tokens":5,"completion_tokens":1,"finish_reason":"length"}',file=sys.stderr)""")
        self.assertEqual(counts, (5, 1))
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
                            ("cancel_rep", {"slot_free_s": 0.1, "next_ttft_s": 0.5}),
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


class ConditionAndCancelTests(unittest.TestCase):
    def test_gpu_conditions(self):
        row = subprocess.CompletedProcess([], 0, "3, 2610, 41, 25.10, P2, 1450\n")
        with patch.object(perf.subprocess, "run", return_value=row):
            self.assertEqual(perf.gpu_conditions()["pstate"], "P2")
        for bad in (subprocess.CompletedProcess([], 1, ""), subprocess.CompletedProcess([], 0, "a\nb\n")):
            with patch.object(perf.subprocess, "run", return_value=bad):
                self.assertIsNone(perf.gpu_conditions())

    def test_cancel_waits_for_the_slot(self):
        proc = Mock()
        proc.stdout.read.return_value = b"x"
        run = Mock()
        proc.poll.return_value = None
        states = iter([1, 1, 0])
        with patch.object(perf.subprocess, "Popen", return_value=proc), \
                patch.object(perf, "budget", side_effect=lambda r, timeout: {"admission_slots_used": next(states)}), \
                patch.object(perf, "stream_timing", return_value=(0.5, 1.0, None, (3, 1))), \
                patch.object(perf, "process_sample", return_value=None), patch.object(perf.time, "sleep"):
            result = perf.cancel_rep(run)
        proc.kill.assert_called_once()
        self.assertIsNotNone(result["slot_free_s"])
        self.assertEqual(result["next_ttft_s"], 0.5)

    def test_host_cpu(self):
        for stdout, code, expected in (("37.5\n", 0, 37.5), ("", 1, None), ("n/a", 0, None)):
            with patch.object(perf.subprocess, "run", return_value=subprocess.CompletedProcess([], code, stdout)):
                self.assertEqual(perf.host_cpu_busy_pct(), expected)

    def test_medians_skip_missing_decode(self):
        reps = [dict(ttft_s=1, decode_tok_s=None, long_ttft_s=2, prefill_tok_s=3)]
        self.assertNotIn("decode_tok_s", perf.medians(reps))


if __name__ == "__main__":
    unittest.main()


class CancellationEvidenceTests(unittest.TestCase):
    def simulate(self, states, exit_code=None, elapsed=0.2):
        proc = Mock()
        proc.poll.return_value = exit_code
        proc.stdout.read.return_value = b"x"
        samples = iter(states)
        with patch.object(perf.subprocess, "Popen", return_value=proc), \
                patch.object(perf, "budget", side_effect=lambda *a, **kw: {
                    "admission_slots_used": next(samples)}), \
                patch.object(perf.time, "sleep"), \
                patch.object(perf.time, "monotonic", side_effect=[0, 0, elapsed, 31, 31]), \
                patch.object(perf, "stream_timing", return_value=(0.1, 1, None)) as follow, \
                patch.object(perf, "process_sample", return_value=None):
            with self.assertRaises(perf.cli.JourneyError):
                perf.cancel_rep(Mock())
            follow.assert_not_called()
            proc.stdout.close.assert_called_once()

    def test_completed_before_abort(self):
        self.simulate([1, 0], exit_code=0)

    def test_no_active_request(self):
        self.simulate([0, 0])

    def test_missing_or_malformed_release(self):
        for value in (False, 0.0, None, 1):
            with self.subTest(value=value):
                self.simulate([1, value, value])

    def test_late_idle_sample(self):
        self.simulate([1, 0], elapsed=31)


class TerminalReceiptTests(unittest.TestCase):
    def test_accept_only_tagged_complete_record(self):
        from io import BytesIO
        prefix = b"gg-core-stream:ours:"
        valid = b'{"prompt_tokens":4,"completion_tokens":2,"finish_reason":"stop"}\n'
        other = b"gg-core-stream:other:" + valid
        self.assertEqual(perf.counts(BytesIO(other + prefix + valid), "ours", 2), (4, 2))
        for record in (other, (prefix + valid) * 2, prefix + b"bad",
                       prefix + valid.replace(b"stop", b"cancelled"),
                       prefix + valid.replace(b":4", b":true"),
                       prefix + valid.replace(b":2", b":3"),
                       prefix + valid.replace(b":2", b":0")):
            with self.subTest(record=record), self.assertRaises(perf.cli.JourneyError):
                perf.counts(BytesIO(record), "ours", 2)

    def test_two_streams_no_replay(self):
        times = [(1, 3, (None, 123), (12, 11)), (2, 3, (None, 124), (600, 1))]
        snaps = iter([(0, 0, 0, 0), (12, 6_000_000, 10, 500_000_000), (612, 606_000_000, 10, 500_000_000)])

        def status_only(binary, env, args, timeout=0):
            # Native counters are read between the timed streams; any other request is inference.
            if args != ["status", "--json"]:
                raise AssertionError("extra inference")
            totals = dict(zip(perf.PHASES_FOR_TEST, next(snaps)))
            return SimpleNamespace(returncode=0, stdout=json.dumps({"gguf_phase_totals": totals}))

        with patch.object(perf, "stream_timing", side_effect=times) as stream, \
                patch.object(perf, "gpu_conditions"), patch.object(perf, "host_cpu_busy_pct"), \
                patch.object(perf, "process_sample", return_value=None), \
                patch.object(perf.cli, "invoke", side_effect=status_only) as invoke:
            row = perf.one_rep(Mock(), [])
        self.assertEqual(stream.call_count, 2)
        self.assertEqual(invoke.call_count, 3)
        self.assertEqual(row["decode_tok_s"], 5)
        self.assertEqual(row["prefill_tok_s"], 300)
        self.assertEqual(row["native_short"]["decode_tok_s"], 20.0)
        self.assertEqual(row["native_long"]["prefill_tok_s"], 1000.0)
        self.assertEqual(row["native_long"]["decode_commits"], 0)

    def test_native_rates_need_complete_counters(self):
        self.assertIsNone(perf.phases("not json"))
        self.assertIsNone(perf.phases(json.dumps({"gguf_phase_totals": {"prefill_tokens_total": 1}})))
        a = dict(zip(perf.PHASES_FOR_TEST, (5, 5, 5, 5)))
        self.assertIsNone(perf.native_rates(a, dict(a, decode_ns_total=1)))
        self.assertIsNone(perf.native_rates(None, a))

    def test_invalid_phase_snapshots_are_unavailable(self):
        def snapshot(value):
            return perf.phases(json.dumps({"gguf_phase_totals": value}))

        valid = dict.fromkeys(perf.PHASES_FOR_TEST, 0)
        self.assertEqual(snapshot(valid), valid)
        for value in ([1], "bad", True, 1, dict(valid, decode_ns_total=-1),
                      dict(valid, decode_ns_total=2**64), dict(valid, decode_ns_total=True)):
            with self.subTest(value=value):
                self.assertIsNone(snapshot(value))
