"""Model-free regression for legacy PowerShell child module isolation."""
import os
import unittest
from unittest.mock import patch

import packaging_test_support as support


class ChildEnvironmentTests(unittest.TestCase):
    def test_legacy_filters_case_insensitively_and_preserves_parent(self):
        parent = {"PATH": "fixture", "PSModulePath": "core-only", "psmodulepath": "also-core",
                  "OTHER": "keep"}
        before = dict(parent)
        result = support.powershell_child_env(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", parent)
        self.assertEqual(result, {"PATH": "fixture", "OTHER": "keep"})
        self.assertEqual(parent, before)

    def test_modern_shell_keeps_normal_environment(self):
        self.assertIsNone(support.powershell_child_env(r"C:\Program Files\PowerShell\7\pwsh.exe",
                                                       {"PSModulePath": "modern"}))

    def test_actual_launch_and_preflight_use_same_child_policy(self):
        legacy = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
        with patch.object(support, "POWERSHELL", legacy), patch.dict(os.environ, {"PSModulePath": "bad"}):
            with patch.object(support.subprocess, "run") as run:
                support.run_ps("fixture.ps1", "-VersionJson", "fixture.json")
                support.powershell_preflight()
            self.assertEqual(run.call_count, 2)
            for call in run.call_args_list:
                self.assertEqual(call.args[0][0], legacy)
                self.assertTrue(all(key.casefold() != "psmodulepath" for key in call.kwargs["env"]))
                self.assertEqual(call.kwargs["env"].get("PATH"), os.environ.get("PATH"))
            self.assertEqual(os.environ["PSModulePath"], "bad")
            self.assertIn("$PSVersionTable.PSVersion", run.call_args_list[1].args[0][-1])
            self.assertNotIn("Get-FileHash", run.call_args_list[1].args[0][-1])


if __name__ == "__main__":
    unittest.main()
