"""Model-free negative controls for the Qwen4 development journey."""
import json
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import qwen4_steps as steps

REFUSAL = b"Error: Protocol error: request rejected by security policy"
GOOD = {"output": "ready", "completion_tokens": 1, "finish_reason": "stop"}


class AcceptanceTests(unittest.TestCase):
    def setUp(self):
        self.run_model = steps.Run(None, None, "fixture", {}, {}, None)
        self.run_model.ask = Mock(return_value=GOOD)

    def invoke(self, code, stdout, stderr, step):
        result = subprocess.CompletedProcess([], code, stdout, stderr)
        with patch.object(steps.cli, "invoke", return_value=result):
            step()

    def test_unrelated_failures_are_not_policy_refusals(self):
        for case in [(1, b"", b"timeout"), (0, b"", REFUSAL),
                     (1, b"answer", REFUSAL), (2, b"", REFUSAL),
                     (1, b"", REFUSAL + b" extra")]:
            with self.subTest(case=case), self.assertRaisesRegex(steps.JourneyError, "injection"):
                self.invoke(*case, self.run_model.refused_recovery)
        self.run_model.ask.assert_not_called()

    def test_refusal_then_recovery(self):
        self.invoke(1, b"", REFUSAL + b"\r\n", self.run_model.refused_recovery)
        self.run_model.ask.assert_called_once()
        self.assertEqual(self.run_model.r["after_refusal"]["completion_tokens"], 1)

    def test_recovery_requires_terminal_answer(self):
        for reason in (None, "cancelled", "error"):
            self.run_model.ask.return_value = dict(GOOD, finish_reason=reason)
            with self.subTest(reason=reason), self.assertRaises(steps.JourneyError):
                self.invoke(1, b"", REFUSAL, self.run_model.refused_recovery)
        self.assertNotIn("after_refusal", self.run_model.r)
        self.run_model.ask.return_value = dict(GOOD, finish_reason="length")
        self.invoke(1, b"", REFUSAL, self.run_model.refused_recovery)

    def test_long_prompt_requires_real_input_coverage_and_answer(self):
        with tempfile.TemporaryDirectory() as temp:
            self.run_model.env["GGQ_TEMP"] = temp
            valid = dict(GOOD, prompt_tokens=4916)
            for changes in (dict(output=" "), dict(completion_tokens=0),
                            dict(finish_reason="cancelled"), dict(prompt_tokens=4915),
                            dict(prompt_tokens=4916.5), dict(prompt_tokens=8192)):
                self.run_model.ask.return_value = dict(valid, **changes)
                with self.subTest(changes=changes), self.assertRaises(steps.JourneyError):
                    self.run_model.long_prompt(8192)
            self.run_model.ask.return_value = valid
            self.run_model.long_prompt(8192)
            self.assertEqual(self.run_model.r["long_prompt"]["context_tokens_used"], 4917)

    def test_capped_context_counts_both_phases(self):
        with tempfile.TemporaryDirectory() as temp:
            self.run_model.env["GGQ_TEMP"] = temp
            for count in (4095, 4097):
                self.run_model.ask.return_value = dict(GOOD, prompt_tokens=12288, completion_tokens=count)
                with self.subTest(count=count), self.assertRaises(steps.JourneyError):
                    self.run_model.long_prompt(32768)
            self.run_model.ask.return_value = dict(GOOD, prompt_tokens=12288, completion_tokens=4096)
            self.run_model.long_prompt(32768)
            self.assertTrue(self.run_model.r["long_prompt"]["text_capped"])

    def test_failed_recovery(self):
        self.run_model.ask.return_value = {}
        with self.assertRaisesRegex(steps.JourneyError, "no-recovery"):
            self.invoke(1, b"", REFUSAL, self.run_model.refused_recovery)

    def test_greedy_requires_two_real_answers(self):
        for pair in [({"output": " "},) * 2, (GOOD, dict(GOOD, completion_tokens=0)),
                     (GOOD, dict(GOOD, completion_tokens=-1)), (GOOD, dict(GOOD, output="different"))]:
            self.run_model.ask.side_effect = pair
            with self.subTest(pair=pair), self.assertRaises(steps.JourneyError):
                self.run_model.repeat()
        self.run_model.ask.side_effect = [GOOD, GOOD]
        self.run_model.repeat()

    def test_status_requires_one_model_and_positive_integer_counters(self):
        model = {"format": "gguf", "state": "ready"}
        self.run_model.daemon_env["GG_CORE_MAX_TOTAL_MEMORY"] = "4096"
        self.run_model.daemon_env["GG_CORE_MAX_CONCURRENT"] = "1"

        def check(models, count, limit=4096, used=25.0, slots=(0, 1)):
            raw = {"models": models, "requests": {"total_requests": count, "tokens_generated": 1}}
            raw["resources"] = {"memory_limit_bytes": limit, "memory_utilization_percent": used,
                                "admission_slots_used": slots[0], "admission_slots_limit": slots[1]}
            self.invoke(0, json.dumps(raw).encode(), b"", self.run_model.status)
        for models, count in [([model, model], 1), ([], 1), ([None], 1),
                              ([model], True), ([model], 0), ([model], "1")]:
            with self.subTest(models=models, count=count), self.assertRaises(steps.JourneyError):
                check(models, count)
        for limit, used in [(0, 25), (8192, 25), (4096, 0), (4096, True),
                            (4096, 101), (4096, float("nan")), (4096, None)]:
            with self.subTest(limit=limit, used=used), self.assertRaisesRegex(steps.JourneyError, "budget"):
                check([model], 1, limit, used)
        for slots in [(1, 1), (None, 1), (0, None), (0, 2), (False, 1), (0.0, 1)]:
            with self.subTest(slots=slots), self.assertRaisesRegex(steps.JourneyError, "admission"):
                check([model], 1, slots=slots)
        check([model], 1)
        check([model], 1, 4096, 100)


class ProcessTelemetryTests(unittest.TestCase):
    def test_windows_sample_and_interval(self):
        result = subprocess.CompletedProcess([], 0, "123,10000000,3145728,15,4,2097152\r\n", "")
        with patch.object(steps.subprocess, "run", return_value=result), \
                patch.object(steps.time, "monotonic_ns", return_value=2_000_000_000):
            sample = steps.process_sample(42)
        prior = (42, 123, 0, 0, 1, 4, 1_000_000_000)
        values = steps.process_metrics(prior, sample)
        self.assertEqual(values["daemon_working_set_mib"], 3)
        self.assertEqual(values["daemon_private_mib"], 2)
        self.assertEqual(values["daemon_threads"], 15)
        self.assertEqual(values["daemon_cpu_percent"], 25)
        self.assertEqual(values["daemon_cpu_seconds"], 1)
        self.assertEqual(values["sample_interval_s"], 1)

    def test_restart_invalid_interval_or_missing_sample_is_unknown(self):
        sample = (42, 123, 10, 0, 1, 4, 2000)
        for prior in [None, sample, (42, 124, 0, 0, 1, 4, 1000),
                      (41, 123, 0, 0, 1, 4, 1000), (42, 123, 11, 0, 1, 4, 1000),
                      (42, 123, 0, 0, 1, 2, 1000), (42, 123, 0, 0, 1, 4, 1999)]:
            self.assertIsNone(steps.process_metrics(prior, sample)["daemon_cpu_percent"])
        self.assertTrue(all(v is None for v in steps.process_metrics(sample, None).values()))

    def test_failed_probe_does_not_mask_journey_result(self):
        for response in [subprocess.CompletedProcess([], 1, "", "denied"),
                         subprocess.CompletedProcess([], 0, "x", ""),
                         subprocess.CompletedProcess([], 0, "1,2,3,4,0", "")]:
            with patch.object(steps.subprocess, "run", return_value=response):
                self.assertIsNone(steps.process_sample(42))
        with patch.object(steps.subprocess, "run", side_effect=subprocess.TimeoutExpired([], 30)):
            self.assertIsNone(steps.process_sample(42))
