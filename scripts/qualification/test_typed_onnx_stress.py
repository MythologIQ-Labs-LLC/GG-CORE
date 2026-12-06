import subprocess
import unittest
import json
import journey_cli as cli
import typed_onnx_stress as stress


class StressControls(unittest.TestCase):
    def test_refusal_requires_correct_reason_and_no_output(self):
        stress.require_refusal(subprocess.CompletedProcess([], 1, b"", b"Error: specific"), "specific")
        for rc, out, err in [(0,b"",b"specific"),(1,b"x",b"specific"),(1,b"",b"other"),(2,b"",b"specific")]:
            with self.assertRaises(cli.JourneyError):
                stress.require_refusal(subprocess.CompletedProcess([],rc,out,err), "specific")

    def test_diagnostics_contain_no_output_or_stderr_bytes(self):
        result = subprocess.CompletedProcess([], 1, b"private-vector", b"private-stderr")
        self.assertEqual(stress.refusal_evidence(result, "specific"),
                         {"exit_code":1,"stdout_empty":False,"stderr_present":True,"expected_reason":False})

    def test_status_requires_null_fields_and_idle_healthy_daemon(self):
        good={"health":"healthy","requests":dict.fromkeys(("p50_latency_ms","p95_latency_ms","p99_latency_ms")),
              "scheduler":{"queue_depth":0,"pending_requests":0}}
        stress.validate_status(json.dumps(good))
        for field in good["requests"]:
            for value in (0, 42, "null"):
                bad=json.loads(json.dumps(good))
                bad["requests"][field]=value
                with self.assertRaises(cli.JourneyError):
                    stress.validate_status(json.dumps(bad))
            bad=json.loads(json.dumps(good))
            del bad["requests"][field]
            with self.assertRaises(cli.JourneyError):
                stress.validate_status(json.dumps(bad))
        for field in good["scheduler"]:
            bad=json.loads(json.dumps(good))
            bad["scheduler"][field]=1
            with self.assertRaises(cli.JourneyError):
                stress.validate_status(json.dumps(bad))
        bad=dict(good,health="degraded")
        with self.assertRaises(cli.JourneyError):
            stress.validate_status(json.dumps(bad))


if __name__ == "__main__":
    unittest.main()
