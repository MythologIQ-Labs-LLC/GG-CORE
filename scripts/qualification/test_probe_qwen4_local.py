import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import probe_qwen4_local as probe


class ProbeTests(unittest.TestCase):
    def simulate(self, fault=""):
        calls = 0

        def invoke(args, **kwargs):
            nonlocal calls
            if args[1] == "models":
                handle = 2 if fault == "reload" and calls else 1
                data = dict(models=[dict(model_id="target", state="ready", handle_id=handle)])
            elif args[1] == "status":
                data = dict(models=[dict(state="ready")],
                            requests=dict(total_requests=calls * (2 if fault == "traffic" else 1),
                                          tokens_generated=calls * (1 if fault == "tokens" else 2)),
                            resources=dict(process_rss_available=True, memory_rss_bytes=42,
                                           process_cpu_available=True, cpu_utilization_percent=0,
                                           admission_slots_used=int(bool(calls) and fault == "busy"),
                                           admission_slots_limit=1))
            else:
                self.assertEqual(args[1], "infer")
                calls += 1
                data = dict(output="" if fault == "empty" else "private text",
                            completion_tokens=True if fault == "bool" else 2)
            return subprocess.CompletedProcess(args, 0, json.dumps(data).encode())

        with patch.object(subprocess, "run", side_effect=invoke), patch.object(probe.time, "sleep"), \
                patch.object(probe.time, "monotonic_ns", side_effect=[0, 100, 200, 500, 600, 800]):
            return probe.run(Path("cli"), "target")

    def test_three_requests_no_output_leak(self):
        summary = self.simulate()
        self.assertEqual(len(summary["runs"]), 3)
        self.assertEqual(summary["median_client_ms"], 0.0002)
        self.assertNotIn("private text", json.dumps(summary))

    def test_invalid_runs_rejected(self):
        for fault in ("busy", "traffic", "tokens", "empty", "reload", "bool"):
            with self.subTest(fault=fault), self.assertRaises((probe.cli.JourneyError, ValueError)):
                self.simulate(fault)
