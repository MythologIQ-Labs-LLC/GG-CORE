"""Model-free source tripwires; the PowerShell native fixtures remain separate."""
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
PACKAGING = ROOT / "scripts/packaging/lib/GgCorePackaging.psm1"
STRICT = ROOT / "scripts/verify-windows-msvc-runtime.ps1"
DEV = ROOT / "scripts/qualification/sdk112_verify_msvc_dev.ps1"
WORKFLOW = ROOT / ".github/workflows/qualify-112-sdk-consolidated.yml"


class HashContract(unittest.TestCase):
    def test_framework_sha256_fail_closed_stream_contract(self):
        body = PACKAGING.read_text().split("function Get-GgSha256", 1)[1].split("function Test-GgVersion", 1)[0]
        for token in ("Get-Item -LiteralPath $Path -Force -ErrorAction Stop",
                      "[System.IO.FileInfo]", "[System.IO.FileAttributes]::ReparsePoint",
                      "[System.IO.FileMode]::Open", "[System.IO.FileAccess]::Read",
                      "[System.IO.FileShare]::Read)",
                      "[System.Security.Cryptography.SHA256]::Create()",
                      "$sha.ComputeHash($stream)", "$digest.Length -ne 32",
                      "$sha.Dispose()", "$stream.Dispose()", ".ToLowerInvariant()"):
            self.assertIn(token, body)
        self.assertNotIn("Get-FileHash", body)
        self.assertNotIn("catch", body)

    def test_dev_manifest_checks_identical_except_hash_primitive(self):
        def common(text):
            return "$stage = " + text.split("$stage = ", 1)[1].split("$exe = ", 1)[0]
        expected = common(STRICT.read_text()).replace(
            "(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()",
            "Get-GgSha256 $path")
        self.assertEqual(common(DEV.read_text()), expected)
        self.assertIn("'gguf' -notin @($meta.features)", STRICT.read_text())
        dev = DEV.read_text()
        self.assertIn("$meta.commit -cne $ExpectedCommit", dev)
        self.assertIn("$meta.target -cne 'windows-x86_64'", dev)
        self.assertIn("'ffi' -notin @($meta.features)", dev)
        self.assertIn("'gguf' -in @($meta.features)", dev)
        self.assertIn("release GGUF closure NOT qualified", dev)

    def test_isolated_workflow_uses_dev_not_strict_release_verifier(self):
        workflow = WORKFLOW.read_text()
        self.assertIn("branches: [research/112-sdk-consolidated-qualification]", workflow)
        self.assertNotIn("verify-windows-msvc-runtime.ps1 -StageDirectory", workflow)
        self.assertEqual(workflow.count("sdk112_verify_msvc_dev.ps1 -StageDirectory"), 2)
        self.assertIn("assert suite.countTestCases()==3", workflow)
        self.assertIn("assert suite.countTestCases()==10", workflow)
        self.assertIn("not result.skipped", workflow)


if __name__ == "__main__":
    unittest.main()
