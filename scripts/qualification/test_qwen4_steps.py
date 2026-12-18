"""Model-free negative controls for the Qwen4 development journey."""
import json
import subprocess
import unittest
from unittest.mock import Mock, patch

import qwen4_steps as steps

REFUSAL = b"Error: Protocol error: request rejected by security policy"
GOOD = {"output": "ready", "completion_tokens": 1}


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

        def check(models, count, limit=4096, used=25.0):
            raw = {"models": models, "requests": {"total_requests": count, "tokens_generated": 1}}
            raw["resources"] = {"memory_limit_bytes": limit, "memory_utilization_percent": used}
            self.invoke(0, json.dumps(raw).encode(), b"", self.run_model.status)
        for models, count in [([model, model], 1), ([], 1), ([None], 1),
                              ([model], True), ([model], 0), ([model], "1")]:
            with self.subTest(models=models, count=count), self.assertRaises(steps.JourneyError):
                check(models, count)
        for limit, used in [(0, 25), (8192, 25), (4096, 0), (4096, True),
                            (4096, 101), (4096, float("nan")), (4096, None)]:
            with self.subTest(limit=limit, used=used), self.assertRaisesRegex(steps.JourneyError, "budget"):
                check([model], 1, limit, used)
        check([model], 1)
        check([model], 1, 4096, 100)
