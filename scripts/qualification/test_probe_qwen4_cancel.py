import contextlib
import unittest
from unittest.mock import Mock, patch
import probe_qwen4_cancel as probe


class RecoveryTests(unittest.TestCase):
    def simulate(self, active=1, residual=50, reason="stop"):
        def status(slot, used=50):
            return dict(resources=dict(admission_slots_used=slot, admission_slots_limit=1,
                        memory_limit_bytes=1000, memory_utilization_percent=used),
                        scheduler=dict(queue_depth=0))
        values = [status(0), status(active), status(0, residual), status(0, residual),
                  dict(output="ready", completion_tokens=1, finish_reason=reason), status(0)]
        client = Mock()
        client.poll.return_value = None
        with patch.object(probe.cli, "list_models", return_value={"qwen4": (1, "ready")}), \
                patch.object(probe.cli, "held_stream", return_value=contextlib.nullcontext(client)), \
                patch.object(probe, "request", side_effect=values), patch.object(probe.time, "sleep"), \
                patch.object(probe.time, "monotonic", side_effect=[0, 1, 2 if residual == 50 else 16]):
            return probe.run(None)

    def test_recovery(self):
        self.assertEqual(self.simulate()["followup"], "PASS")

    def test_failures(self):
        for args in [dict(active=0), dict(active=True), dict(residual=60), dict(reason="deadline")]:
            with self.subTest(args=args), self.assertRaises(probe.cli.JourneyError):
                self.simulate(**args)
