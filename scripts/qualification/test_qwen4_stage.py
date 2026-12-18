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

    def test_process_first_and_clean_exits(self):
        from qwen4_stage import reclamation
        receipt = dict(steps={"unload": "PASS"}, shutdowns=[dict(exit=0, forced_kill=False) for _ in range(2)],
                       daemon_gpu_mib=dict(loaded=3146, after_unload=250), gpu_held_after_unload_mib=1859)
        self.assertEqual(reclamation(receipt)["verdict"], "PASS")
        self.assertEqual(reclamation(receipt)["unload_source"], "daemon")
        receipt["shutdowns"][1]["forced_kill"] = True
        self.assertEqual(reclamation(receipt)["verdict"], "FAIL")
        receipt["steps"]["unload"] = "FAIL"
        self.assertEqual(reclamation(receipt)["failures"], ["unload", "shutdown"])
