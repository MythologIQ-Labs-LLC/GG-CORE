import tempfile
import unittest
from pathlib import Path

from qwen4_stage import capture, NAMES


class StageTests(unittest.TestCase):
    def test_replaced_or_missing(self):
        with tempfile.TemporaryDirectory() as temp:
            binary = Path(temp) / NAMES[0]
            for name in NAMES:
                (binary.parent / name).write_bytes(name.encode())
            for name in NAMES:
                with self.subTest(name=name):
                    path = binary.parent / name
                    receipt = {}
                    self.assertTrue(capture(receipt, binary, "before"))
                    path.write_bytes(b"new")
                    self.assertFalse(capture(receipt, binary, "after"))
                    self.assertNotIn("stage_rechecked", receipt)
                    path.unlink()
                    self.assertFalse(capture({}, binary, "before"))
                    path.write_bytes(name.encode())

    def test_stable(self):
        with tempfile.TemporaryDirectory() as temp:
            binary = Path(temp) / NAMES[0]
            for name in NAMES:
                (binary.parent / name).write_bytes(name.encode())
            receipt = {}
            for phase in ("before", "after"):
                self.assertTrue(capture(receipt, binary, phase))
            self.assertTrue(receipt["stage_rechecked"])
            self.assertEqual(len(receipt["stage_sha256"]), 4)
