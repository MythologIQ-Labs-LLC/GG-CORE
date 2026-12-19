import subprocess
import unittest
from unittest.mock import Mock, patch

import qwen4_perf as perf


class PerfTests(unittest.TestCase):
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
        states = iter([1, 1, 0])
        with patch.object(perf.subprocess, "Popen", return_value=proc), \
                patch.object(perf, "budget", side_effect=lambda r: {"admission_slots_used": next(states)}), \
                patch.object(perf, "stream_timing", return_value=(0.5, 1.0, None)), \
                patch.object(perf, "process_sample", return_value=None), patch.object(perf.time, "sleep"):
            result = perf.cancel_rep(run)
        proc.kill.assert_called_once()
        self.assertIsNotNone(result["slot_free_s"])
        self.assertEqual(result["next_ttft_s"], 0.5)

    def test_medians_skip_missing_decode(self):
        reps = [dict(ttft_s=1, decode_tok_s=None, long_ttft_s=2, prefill_tok_s=3)]
        self.assertNotIn("decode_tok_s", perf.medians(reps))


if __name__ == "__main__":
    unittest.main()
