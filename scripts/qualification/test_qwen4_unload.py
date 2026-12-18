"""Model-free controls for the Qwen4 unload reclaim check (#289)."""
import subprocess
import unittest
from unittest.mock import Mock, patch

import qwen4_steps as steps


class UnloadReclaimTests(unittest.TestCase):
    def unload(self, per_process, device_after, listed=(), code=0):
        run = steps.Run(None, None, "fixture", {}, {}, None)
        run.daemon = Mock(pid=42, poll=Mock(return_value=None))
        run.r["memory"]["before_serve"] = {"gpu_used_mib": 400}
        done = subprocess.CompletedProcess([], code, b"", b"")
        with patch.object(steps.cli, "invoke", return_value=done), \
                patch.object(steps.cli, "list_models", return_value=list(listed)), \
                patch.object(steps.time, "sleep"), \
                patch.object(steps, "gpu_used_mib", return_value=device_after), \
                patch.object(steps, "gpu_process_mib", side_effect=per_process):
            run.unload()
        return run.r

    def test_daemon_reclaim_is_judged_on_its_own_memory(self):
        # Another desktop client raised the device total; the daemon released.
        r = self.unload([3146, 250], 2259)
        self.assertEqual(r["daemon_gpu_mib"], {"loaded": 3146, "after_unload": 250})
        self.assertEqual(r["gpu_held_after_unload_mib"], 1859)

    def test_daemon_still_holding_fails_even_when_device_total_looks_clean(self):
        with self.assertRaisesRegex(steps.JourneyError, "not-reclaimed"):
            self.unload([3146, 1800], 400)

    def test_blind_or_missing_counter_falls_back_to_device_total(self):
        for per_process in ([None, None], [100, 0], [3146, None]):
            with self.subTest(per_process=per_process), \
                    self.assertRaisesRegex(steps.JourneyError, "not-reclaimed"):
                self.unload(list(per_process), 2259)
        self.unload([None, None], 600)

    def test_unknown_device_total_without_attribution_fails(self):
        with self.assertRaisesRegex(steps.JourneyError, "not-reclaimed"):
            self.unload([None, None], None)

    def test_failed_or_incomplete_unload_still_fails(self):
        for kw in ({"code": 1}, {"listed": ["fixture"]}):
            with self.subTest(kw=kw), self.assertRaisesRegex(steps.JourneyError, "unload-failed"):
                self.unload([3146, 250], 400, **kw)


class CounterParseTests(unittest.TestCase):
    def test_counter_output(self):
        cases = [("2,262144000\r\n", 250), ("0,0", None), ("x", None), ("1,-5", None)]
        for text, want in cases:
            with self.subTest(text=text), patch.object(steps.time, "sleep"), patch.object(
                    steps.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, text, "")):
                self.assertEqual(steps.gpu_process_mib(42), want)
        failed = subprocess.CompletedProcess([], 1, "", "denied")
        with patch.object(steps.subprocess, "run", return_value=failed) as run, \
                patch.object(steps.time, "sleep"):
            self.assertIsNone(steps.gpu_process_mib(42))
        self.assertEqual(run.call_count, 3)
        for pid in (None, 0, -1, True):
            self.assertIsNone(steps.gpu_process_mib(pid))

    def test_a_missed_reading_is_retried(self):
        ok = subprocess.CompletedProcess([], 0, "1,1048576000", "")
        missing = subprocess.CompletedProcess([], 0, "0,0", "")
        with patch.object(steps.subprocess, "run", side_effect=[missing, ok]) as run, \
                patch.object(steps.time, "sleep"):
            self.assertEqual(steps.gpu_process_mib(42), 1000)
        self.assertEqual(run.call_count, 2)


if __name__ == "__main__":
    unittest.main()
