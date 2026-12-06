"""Negative controls for the structured CLI acceptance harness."""
import subprocess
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

    def test_refusal_requires_explicit_failure_and_empty_output(self):
        gate.require_refusal(result(1, stderr=b"refused"))
        for bad in (result(), result(1), result(1, b" ", b"refused"),
                    result(2, stderr=b"usage"), result(-9, stderr=b"terminated")):
            with self.assertRaises(cli.JourneyError):
                gate.require_refusal(bad)


if __name__ == "__main__":
    unittest.main()
