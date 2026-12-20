import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import glimmer_cpu
from test_glimmer_verify import fixture


class DriverTests(unittest.TestCase):
    def simulate(self, fault=None):
        with tempfile.TemporaryDirectory() as temp:
            model = Path(temp) / "fixture"
            model.touch()
            out = Path(temp) / "results"
            calls = []

            def cargo(cmd, **kwargs):
                env = kwargs["env"]
                mode = env["GG_CORE_GLIMMER_SWA"]
                calls.append((mode, "--ignored" in cmd))
                self.assertIn("--offline", cmd)
                self.assertEqual(Path(env["CARGO_TARGET_DIR"]), out.resolve() / mode)
                if fault == "cargo":
                    raise subprocess.CalledProcessError(1, cmd)
                lines = fixture(str(mode == "reduced").lower())
                if "--ignored" not in cmd:
                    lines = [] if fault == "skip" else lines[-1:]
                elif fault == "missing":
                    lines.pop(0)
                kwargs["stdout"].write("\n".join(lines).encode())

            git = ["dirty" if fault == "dirty" else "", "abc", "def" if fault == "drift" else "abc", ""]
            with patch.object(subprocess, "check_output", side_effect=git), \
                    patch.object(subprocess, "run", side_effect=cargo):
                if fault:
                    with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                        glimmer_cpu.run(model, out)
                    self.assertFalse((out / "result.json").exists())
                else:
                    glimmer_cpu.run(model, out)
                    self.assertTrue((out / "result.json").exists())
                    self.assertEqual(calls, [(m, n) for m in ("full", "reduced") for n in (False, True)])

    def test_both_modes(self):
        self.simulate()

    def test_failed_runs(self):
        for fault in ("dirty", "cargo", "skip", "missing", "drift"):
            with self.subTest(fault=fault):
                self.simulate(fault)
