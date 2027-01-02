import subprocess
import unittest
import json
import journey_cli as cli
import typed_onnx_stress as stress


ROW = {"dimensions": 384, "vector": [0.5] * 384}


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

    def daemon_replies(self):
        over = {"type": "typed_inference_response", "request_id": 1, "error_code": "input_invalid",
                "error": "Input validation failed: batch exceeds maximum size: 33 > 32"}
        within = {"type": "typed_inference_response", "request_id": 2,
                  "result": {"kind": "embedding_batch", "items": [ROW] * 32}}
        return over, within, {"type": "error", "code": 401, "message": "Not authenticated"}

    def test_daemon_side_batch_refusal_accepts_only_the_specific_refusal(self):
        stress.validate_daemon_batch_limit(*self.daemon_replies())
        bad_over = [{"result": {"kind": "embedding_batch", "items": []}}, {"error_code": "execution_failed"},
                    {"error": "Model not loaded: minilm"}, {"request_id": 9}, {"type": "error"}]
        for change in bad_over:
            over, within, anonymous = self.daemon_replies()
            with self.assertRaisesRegex(cli.JourneyError, "daemon-batch-limit-not-refused"):
                stress.validate_daemon_batch_limit(dict(over, **change), within, anonymous)

    def test_daemon_must_recover_and_refuse_anonymous_callers(self):
        over, within, anonymous = self.daemon_replies()
        for change in ({"result": None}, {"error": "busy"}, {"request_id": 1}, {"type": "error"},
                       {"error_code": "execution_failed"},
                       {"result": {"kind": "embedding_batch", "items": [ROW] * 31}},
                       {"result": {"kind": "embedding_batch", "items": [{}] * 32}},
                       {"result": {"kind": "embedding_batch", "items": [ROW] * 31 + [7]}},
                       {"result": {"kind": "embedding", "items": [ROW] * 32}}):
            with self.assertRaisesRegex(cli.JourneyError, "daemon-batch-limit-no-recovery"):
                stress.validate_daemon_batch_limit(over, dict(within, **change), anonymous)
        for bad in (within, {"type": "error", "code": 500}, over):
            with self.assertRaisesRegex(cli.JourneyError, "daemon-unauthenticated-typed-not-refused"):
                stress.validate_daemon_batch_limit(over, within, bad)

    def test_exercise_reports_the_daemon_side_proof_it_ran(self):
        from unittest.mock import Mock, patch
        ok = subprocess.CompletedProcess([], 0, b"{}", b"")
        names = ("validate_status", "validate_embedding", "validate_classification",
                 "require_batch", "specific_refusals")
        for name in names:
            self.enterContext(patch.object(stress, name))
        self.enterContext(patch.object(stress, "invoke_json", return_value={"label": "POSITIVE"}))
        self.enterContext(patch.object(cli, "invoke", return_value=ok))
        spec = {"embedding": {"id": "e"}, "classification": {"id": "c"}}
        with patch.object(stress, "daemon_batch_limit", return_value=1) as proof, \
                patch.object(stress.daemon_contract, "exercise", return_value={"active_cancel": "NOT_OBSERVED"}) as direct:
            checks = stress.exercise(None, {"k": "v"}, spec, Mock(poll=lambda: None))
        proof.assert_called_once_with({"k": "v"}, "e")
        direct.assert_called_once_with({"k": "v"}, "e", "c")
        self.assertEqual(checks["daemon_side_batch_refusal"], 1)
        self.assertEqual(checks["daemon_contract"], {"active_cancel": "NOT_OBSERVED"})

    def test_raw_transport_failure_is_a_failure_not_a_refusal(self):
        from unittest.mock import patch
        with patch.object(stress.raw_ipc, "session", side_effect=stress.raw_ipc.RawIpcError("raw-ipc-timeout")):
            with self.assertRaisesRegex(cli.JourneyError, "raw-ipc-timeout"):
                stress.daemon_batch_limit({}, "minilm")


if __name__ == "__main__":
    unittest.main()
