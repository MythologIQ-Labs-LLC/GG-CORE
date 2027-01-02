"""Model-free controls of the actual combined qualification plumbing."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import sdk112_c_identity_gate as gate
import sdk112_header_compile_probe as probe
import sdk112_harness as harness

ROOT = gate.ROOT
WORKFLOW = ROOT / "scripts/qualification/fixtures/sdk112/qualify-112-sdk-consolidated.yml"
LINK = ROOT / "scripts/qualification/sdk112_link_and_run.ps1"


class NativeEvidenceControls(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        self.raw = gate.expected_fixture(Path(os.environ.get("SDK112_HISTORICAL_HEADER", str(gate.inventory.HISTORICAL_HEADER))).read_bytes())
        self.header = self.dir / "gg_core.h"
        self.header.write_bytes(self.raw)
        self.names = sorted(gate.baseline()["declarations"] | {gate.NAME: gate.DECL})
        self.dump = self.dir / "exports.txt"
        self.rows = "".join(f"    {i+1}  {i:02X} 00001000 {name}\n" for i, name in enumerate(self.names))

    def verify(self, rows):
        self.dump.write_text(rows, encoding="utf-8")
        return harness.verify_exports(self.header, self.dump)

    def test_export_exact_roster(self):
        self.verify(self.rows)

    def test_export_missing_duplicate_extra_and_forwarded_fail(self):
        for mutation in (self.rows.split("\n", 1)[1],
                         self.rows + self.rows.split("\n", 1)[0] + "\n",
                         self.rows + "    55  33 00002000 core_extra\n",
                         self.rows + "    55  33 00002000 core_extra = foreign.other\n",
                         self.rows.replace(gate.NAME, gate.NAME + " = foreign.other")):
            with self.subTest(mutation=mutation[-100:]), self.assertRaises(ValueError):
                self.verify(mutation)

    def test_native_header_crlf_keeps_semantic_shape_and_distinct_hash(self):
        a = gate.check_header(self.raw)
        b = gate.check_header(self.raw.replace(b"\n", b"\r\n"))
        self.assertNotEqual(a["header_sha256"], b["header_sha256"])
        self.assertEqual(b["declarations"], 32)

    def test_msvc_command_mode(self):
        for language, std, mode in [("c", "c11", "/TC"), ("c++", "c++17", "/TP")]:
            with patch.object(probe.subprocess, "run") as run:
                probe.syntax_check("cl", std, language, self.dir, "int example;")
                args = run.call_args.args[0]
                for expected in ["cl", "/Zs", "/WX", "/std:" + std, mode, "/I" + str(self.dir)]:
                    self.assertIn(expected, args)

    def test_capture_exact_and_invalid_pins_fail_without_output(self):
        exe = self.dir / "cli.exe"
        exe.touch()
        out = self.dir / "identity.json"
        pins = ("a" * 40, "1.0.0-rc.1", "windows-x86_64", ["ffi"])
        doc = dict(zip(gate.KEYS, ["GG-CORE", pins[1], pins[0], "2026-12-28",
                                   "1.97.0", pins[3], "V1", pins[2], "not-compiled"]))
        raw = json.dumps(doc, separators=(",", ":")).encode() + b"\r\n"
        with patch.object(gate.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, raw, b"")) as run:
            gate.capture_document(exe, out, *pins)
            self.assertEqual(out.read_bytes(), raw)
            self.assertEqual(run.call_args.args[0], [str(exe.resolve()), "version", "--json"])
        out.unlink()
        doc["commit"] = "unknown"
        doc["cuda_architectures"] = "not-compiled"
        invalid = json.dumps(doc).encode()
        with patch.object(gate.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, invalid, b"")):
            with self.assertRaises(ValueError):
                gate.capture_document(exe, out, *pins)
        self.assertFalse(out.exists())

    def test_non_cuda_producer_refuses_cuda_architectures(self):
        doc = dict(zip(gate.KEYS, ["GG-CORE", "1.0.0-rc.1", "a" * 40, "2026-12-28", "1.97.0",
                                  ["ffi"], "V1", "windows-x86_64", "120a-real"]))
        with self.assertRaises(ValueError):
            gate.check_document(json.dumps(doc).encode(), "a" * 40, "1.0.0-rc.1", "windows-x86_64", ["ffi"])


class WorkflowControls(unittest.TestCase):
    @staticmethod
    def validate(workflow, link):
        # Explicit source mutation tripwires; these cannot execute PowerShell.
        for marker in ("git','show','HEAD:scripts/qualification/fixtures/sdk112/gg_core_31.h",
                       "51d2647c7aa8a40e51f066ad30d91ad4f2768267f3ec31267c0c223c1fec18eb",
                       "Remove-Item include/gg_core.h", "cargo build --locked --release --features ffi",
                       "sdk112_verify_generated_header.ps1", "Get-GgSha256 $nativeHeader",
                       "$generatedHash -cne $retainedHash",
                       "ffi::build_identity::tests", "version_info::tests",
                       "tests::archives_can_be_stamped_but_checkout_mismatch_fails_closed",
                       "Retain native-generated header evidence", "sdk112_harness.py') audit",
                       "-HistoricalHeader $env:SDK112_HISTORICAL_HEADER -IdentityDocument $archiveIdentity"):
            if marker not in workflow:
                raise ValueError("missing native evidence gate: " + marker)
        ordered = ["Remove-Item include/gg_core.h", "cargo build --locked --release --features ffi",
                   "sdk112_verify_generated_header.ps1", "Retain native-generated header evidence",
                   "Execute exact portable producer Package step", "Build actual offline dev package"]
        if [workflow.index(x) for x in ordered] != sorted(workflow.index(x) for x in ordered):
            raise ValueError("native header must precede packaging")
        if workflow.count("--commit $env:GITHUB_SHA --version 1.0.0-rc.1 --target windows-x86_64 --features ffi") != 2:
            raise ValueError("missing exact producer or archive pin")
        for marker in ("Copy-Item -LiteralPath $history", "verify-imports $legacyHeader $oldDump",
                       "verify-imports $header $dump", "verify-exports $header $exports",
                       "foreach ($consumer in @($exe, $legacyExe))",
                       "& $identityExe $wrong", "$LASTEXITCODE -ne 2", "identity recovery failed"):
            if marker not in link:
                raise ValueError("missing native consumer control: " + marker)

    def test_exact_workflow_controls(self):
        self.validate(WORKFLOW.read_text(), LINK.read_text())

    def test_gate_mutations_rejected(self):
        workflow, link = WORKFLOW.read_text(), LINK.read_text()
        for original, replacement in [
            ("git','show','HEAD:scripts/qualification/fixtures/sdk112/gg_core_31.h", "historical-working-tree"),
            ("Remove-Item include/gg_core.h", "keep stale header"),
            ("$generatedHash -cne $retainedHash", "$false"),
            ("sdk112_verify_generated_header.ps1", "no-header-gate.ps1"),
            ("--features ffi", "--features gguf"),
            ("verify-imports $legacyHeader $oldDump", "skip legacy imports"),
            ("verify-exports $header $exports", "skip exports"),
            ("$LASTEXITCODE -ne 2", "$LASTEXITCODE -eq 0"),
        ]:
            with self.subTest(original=original), self.assertRaises(ValueError):
                self.validate(workflow.replace(original, replacement), link.replace(original, replacement))


if __name__ == "__main__":
    unittest.main()
