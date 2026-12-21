"""Negative controls for the structured CLI acceptance harness."""
import subprocess
import tempfile
from pathlib import Path
from unittest.mock import patch
import unittest

import journey_cli as cli
import structured_cli_gate as gate


def result(rc=0, stdout=b"", stderr=b""):
    return subprocess.CompletedProcess([], rc, stdout, stderr)


class ReceiptControls(unittest.TestCase):
    def test_requires_all_cells(self):
        self.assertEqual(gate.gate_verdict({}), "INCOMPLETE")
        self.assertEqual(gate.gate_verdict({"identity": "FAIL:mismatch"}), "FAIL")
        cells = dict.fromkeys(gate.STEPS, "PASS")
        self.assertEqual(gate.gate_verdict(cells), "PASS")
        cells["no_tool"] = "NOT_RUN:fixture"
        self.assertEqual(gate.gate_verdict(cells), "INCOMPLETE")
        cells["no_tool"] = "FAIL:unexpected"
        self.assertEqual(gate.gate_verdict(cells), "FAIL")

    def test_each_missing_cell_and_extra_cell_are_incomplete(self):
        complete = dict.fromkeys(gate.STEPS, "PASS")
        for name in gate.STEPS:
            with self.subTest(missing=name):
                self.assertEqual(gate.gate_verdict({k: v for k, v in complete.items()
                                                    if k != name}), "INCOMPLETE")
        self.assertEqual(gate.gate_verdict(dict(complete, unexpected="PASS")), "INCOMPLETE")
        self.assertEqual(gate.gate_verdict(dict(complete, unexpected="FAIL:extra")), "FAIL")

    def test_exact_document(self):
        gate.require_complete(result(stdout=b'{"color":"blue"}\n'), {"color": "blue"})
        for bad in (b'{"color":"red"}', b'{"color":"blue","color":"blue"}',
                    b'{"color":"blue","extra":true}', b'{"color":"blue"}{}',
                    b'\xff', b'', b' ' * 65539):
            with self.subTest(bad=bad[:20]), self.assertRaises(cli.JourneyError):
                gate.require_complete(result(stdout=bad), {"color": "blue"})
        with self.assertRaises(cli.JourneyError):
            gate.require_complete(result(1, b'{"color":"blue"}'), {"color": "blue"})

    def test_transport_failure_is_not_a_refusal(self):
        with self.assertRaises(cli.JourneyError):
            gate.require_refusal(result(1, stderr=b"connection failed"), "wrong_auth")

    def test_case_specific_refusals(self):
        diagnostics = {
            "wrong_auth": b"daemon refused authentication or the handshake",
            "missing_auth": b"daemon refused authentication or the handshake",
            "unsupported_schema": b"invalid or unsupported structured schema",
            "missing_model": b"structured request refused (ModelNotLoaded)",
            "token_exhaustion": b"structured request refused (TokenLimit)",
        }
        for case, reason in diagnostics.items():
            line = b"structured: Protocol error: " + reason
            for suffix in (b"", b"\n", b"\r\n"):
                status = gate.require_refusal(result(1, stderr=line + suffix), case)
                self.assertEqual(status, "PASS")
            for bad in (result(), result(1), result(1, b" ", line), result(2, stderr=line),
                        result(-9, stderr=line), result(1, stderr=line + b"\nother"),
                        result(1, stderr=b"connection failed")):
                with self.subTest(case=case), self.assertRaises(cli.JourneyError):
                    gate.require_refusal(bad, case)
            for other, message in diagnostics.items():
                if message != reason:
                    with self.assertRaises(cli.JourneyError):
                        gate.require_refusal(result(1, stderr=line), other)

    def test_only_one_token_case_accepts_the_budget_diagnostic(self):
        limit = b"structured: Protocol error: structured request refused (TokenLimit)"
        for case in gate.REFUSALS:
            if case != "token_exhaustion":
                with self.assertRaises(cli.JourneyError):
                    gate.require_refusal(result(1, stderr=limit), case)
        for invalid in (limit + b" extra", limit + b"\nprivate", limit.lower()):
            with self.assertRaises(cli.JourneyError):
                gate.require_refusal(result(1, stderr=invalid), "token_exhaustion")

    def test_execution_failed_does_not_certify_token_limit(self):
        cells = dict.fromkeys(gate.STEPS, "PASS")
        cells["token_exhaustion"] = gate.require_refusal(
            result(1, stderr=b"structured: Protocol error: structured request refused (ExecutionFailed)"),
            "token_exhaustion")
        self.assertEqual(gate.gate_verdict(cells), "INCOMPLETE")

    def test_recovery_runs_after_ambiguous_refusal(self):
        journey = gate.Journey(None, {"model_a": {"id": "fixture"}, "model_b": {}}, None, {})
        journey.identity = journey.serve = lambda: None
        ok = result(stdout=b'{"color":"blue"}')
        handshake = result(1, stderr=b"structured: Protocol error: daemon refused authentication or the handshake")
        replies = [ok, ok, result(stdout=b'{"tool":"lookup","arguments":{"color":"blue"}}'),
                   result(stdout=b'{"tool":"none"}'), handshake, handshake,
                   result(1, stderr=b"structured: Protocol error: structured request refused (ModelNotLoaded)"),
                   result(1, stderr=b"structured: Protocol error: invalid or unsupported structured schema"),
                   result(1, stderr=b"structured: Protocol error: structured request refused (ExecutionFailed)"),
                   ok]
        with tempfile.TemporaryDirectory() as temp, patch.object(cli, "invoke", side_effect=replies):
            cells = gate.Gate(journey, Path(temp)).run()
        self.assertEqual(cells["recovery"], "PASS")
        self.assertEqual(cells["token_exhaustion"], "REVIEW:generic-execution-failure")
        self.assertEqual(gate.gate_verdict(cells), "INCOMPLETE")
        self.assertEqual(list(cells.values()).count("PASS"), len(gate.STEPS) - 1)

        replies[-2] = result(1, stderr=b"structured: Protocol error: structured request refused (TokenLimit)")
        fresh = gate.Journey(None, journey.spec, None, {})
        fresh.identity = fresh.serve = lambda: None
        with tempfile.TemporaryDirectory() as temp, patch.object(cli, "invoke", side_effect=replies) as invoke:
            passed = gate.Gate(fresh, Path(temp)).run()
        self.assertEqual(gate.gate_verdict(passed), "PASS")
        for request, budget in zip(invoke.call_args_list[-2:], ["1", "128"]):
            args = request.args[2]
            self.assertEqual(args[args.index("--max-tokens") + 1], budget)

    def test_deep_json_is_a_controlled_failure(self):
        with self.assertRaises(cli.JourneyError):
            gate.require_complete(result(stdout=b"[" * 3000 + b"]" * 3000), {})


if __name__ == "__main__":
    unittest.main()
