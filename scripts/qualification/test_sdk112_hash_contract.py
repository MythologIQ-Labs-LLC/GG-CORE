"""Model-free source tripwires; the PowerShell native fixtures remain separate."""
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
PACKAGING = ROOT / "scripts/packaging/lib/GgCorePackaging.psm1"
STRICT = ROOT / "scripts/verify-windows-msvc-runtime.ps1"
DEV = ROOT / "scripts/qualification/sdk112_verify_msvc_dev.ps1"
WORKFLOW = ROOT / "scripts/qualification/fixtures/sdk112/qualify-112-sdk-consolidated.yml"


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
        self.assertIn("branches: [research/112-c-sdk-identity-format-qualification]", workflow)
        self.assertNotIn("verify-windows-msvc-runtime.ps1", workflow)
        self.assertEqual(workflow.count("sdk112_verify_msvc_dev.ps1"), 2)
        self.assertIn("sdk112_verify_msvc_dev.ps1 -StageDirectory $dir -ExpectedCommit $env:GITHUB_SHA", workflow)
        self.assertIn("sdk112_verify_msvc_dev.ps1') -StageDirectory $pkg -ExpectedCommit $env:GITHUB_SHA", workflow)
        self.assertIn("assert suite.countTestCases()==3", workflow)
        self.assertIn("assert suite.countTestCases()==10", workflow)
        self.assertIn("not result.skipped", workflow)

    def test_package_script_paths_are_explicit_and_preflight_runs_before_compile(self):
        workflow = WORKFLOW.read_text()
        root = "$workspace = (Resolve-Path -LiteralPath $env:GITHUB_WORKSPACE -ErrorAction Stop).Path"
        resolve = "$packagingModule = (Resolve-Path -LiteralPath (Join-Path $workspace 'scripts/packaging/lib/GgCorePackaging.psm1') -ErrorAction Stop).Path"
        load = "Import-Module -Name $packagingModule -Force -ErrorAction Stop"
        command = "Get-Command Get-GgSha256 -Module GgCorePackaging -ErrorAction Stop | Out-Null"
        before = workflow.split("name: Source, format and native fixture gate", 1)[1].split("cargo build --locked", 1)[0]
        after = workflow.split("name: Build actual offline dev package and audit both archives", 1)[1]
        for block in (before, after):
            offsets = [block.index(marker) for marker in (root, resolve, load, command)]
            self.assertEqual(offsets, sorted(offsets))
            self.assertEqual(len(set(offsets)), 4)
        self.assertNotIn("Import-Module scripts/", workflow)
        for script in ("scripts/packaging/build-release-package.ps1", "scripts/qualification/sdk112_verify_msvc_dev.ps1", "scripts/qualification/sdk112_link_and_run.ps1"):
            self.assertIn("& (Join-Path $workspace '" + script + "')", after)
        for operation in ("audit", "dev-pe"):
            self.assertIn("python (Join-Path $workspace 'scripts/qualification/sdk112_harness.py') " + operation, after)


if __name__ == "__main__":
    unittest.main()
