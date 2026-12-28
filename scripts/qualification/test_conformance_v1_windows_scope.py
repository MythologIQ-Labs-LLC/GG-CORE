"""Model-free controls for explicit Dec 23 owner scope, not native conformance."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from test_conformance_receipts import MANIFEST, PATH, SOURCE, assertion, mod


class WindowsV1ScopeTests(unittest.TestCase):
    def run_cli(self, evidence=None, scope=True, matrix=True, strict=True):
        args = [sys.executable, "-I", str(PATH), "--source-sha", SOURCE]
        if matrix:
            args.append("--platform-matrix")
        if scope:
            args.append("--v1-windows-scope")
        if strict:
            args.append("--fail-on-incomplete")
        with tempfile.TemporaryDirectory() as directory:
            if evidence is not None:
                path = Path(directory, "evidence.json")
                path.write_text(json.dumps(evidence), encoding="utf-8")
                args += ["--evidence", str(path)]
            return subprocess.run(args, capture_output=True, text=True)

    def windows_receipts(self, directory):
        path = Path(directory, "synthetic.bin")
        path.write_bytes(b"test bytes, not a GG-CORE binary or model")
        pin = hashlib.sha256(path.read_bytes()).hexdigest()
        return [
            assertion(case, evidence_ref="synthetic-conformance-control",
                      binary_path=str(path), binary_sha256=pin,
                      model_path=str(path), model_sha256=pin,
                      model_license_ref="synthetic test license assertion",
                      observed_target=case.get("required_cli_target"))
            for case in mod.platform_matrix(MANIFEST)["cases"]
            if case["platform"] == "windows"
        ]

    def test_empty_scope_preserves_entire_matrix(self):
        result = self.run_cli()
        self.assertEqual(result.returncode, 1)
        report = json.loads(result.stdout)
        self.assertEqual(len(report["cases"]), 31)
        self.assertEqual(report["counts"]["NOT_RUN"], 31)
        self.assertEqual(report["v1_scope"]["required_counts"]["NOT_RUN"], 12)
        self.assertEqual(report["v1_scope"]["deferred_counts"]["NOT_RUN"], 19)
        self.assertEqual({r["platform"] for r in report["cases"] if r["v1_scope"] == "REQUIRED"},
                         {"windows"})
        self.assertEqual({r["platform"] for r in report["cases"] if r["v1_scope"] == "DEFERRED_PLATFORM"},
                         {"linux", "macos"})

    def test_recorded_windows_completion_does_not_authorize_release(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = self.windows_receipts(directory)
            result = self.run_cli(evidence)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["v1_scope"]["required_counts"]["RECORDED_PASS"], 12)
            self.assertEqual(report["v1_scope"]["deferred_counts"]["NOT_RUN"], 19)
            self.assertEqual(report["counts"]["RECORDED_PASS"], 12)
            self.assertEqual((report["status"], report["release_authorized"], report["evidence_attested"]),
                             ("HOLD", False, False))
            unscoped = self.run_cli(evidence, scope=False)
            self.assertEqual(unscoped.returncode, 1)
            self.assertNotIn("v1_scope", json.loads(unscoped.stdout))

    def test_missing_or_nonpass_required_remains_blocking(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = self.windows_receipts(directory)
            missing = self.run_cli(evidence[:-1])
            self.assertEqual(missing.returncode, 1)
            self.assertEqual(json.loads(missing.stdout)["v1_scope"]["required_counts"]["NOT_RUN"], 1)
            for state in ("FAIL", "NOT_RUN", "UNSUPPORTED"):
                with self.subTest(state=state):
                    modified = [dict(evidence[0], status=state, owner_decision_ref="synthetic"),
                                *evidence[1:]]
                    result = self.run_cli(modified)
                    self.assertEqual(result.returncode, 1)
                    self.assertEqual(json.loads(result.stdout)["v1_scope"]["required_counts"][state], 1)

    def test_deferred_failure_retains_raw_status(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = self.windows_receipts(directory)
            linux = next(c for c in mod.platform_matrix(MANIFEST)["cases"] if c["platform"] == "linux")
            result = self.run_cli([*evidence, assertion(linux, status="FAIL")])
            self.assertEqual(result.returncode, 0)
            report = json.loads(result.stdout)
            self.assertEqual(report["counts"]["FAIL"], 1)
            self.assertEqual(report["v1_scope"]["deferred_counts"]["FAIL"], 1)
            self.assertFalse(report["release_authorized"])

    def test_malformed_or_wrong_platform_deferred_receipt_not_skipped(self):
        linux = next(c for c in mod.platform_matrix(MANIFEST)["cases"] if c["platform"] == "linux")
        result = self.run_cli([assertion(linux, status="FAIL", source_sha="b"*40)])
        self.assertEqual(result.returncode, 2)
        self.assertIn("stale source SHA", result.stderr)
        self.assertEqual(result.stdout, "")
        result = self.run_cli([assertion(linux, status="FAIL", platform="windows")])
        self.assertEqual(result.returncode, 2)
        self.assertIn("wrong platform", result.stderr)

    def test_scope_without_matrix_refused(self):
        result = self.run_cli(matrix=False)
        self.assertEqual(result.returncode, 2)
        self.assertIn("requires --platform-matrix", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_default_full_matrix_unchanged(self):
        result = self.run_cli(scope=False)
        self.assertEqual(result.returncode, 1)
        report = json.loads(result.stdout)
        self.assertEqual(report["counts"]["NOT_RUN"], 31)
        self.assertNotIn("v1_scope", report)
        self.assertTrue(all("v1_scope" not in row for row in report["cases"]))

    def test_scope_non_strict_is_report_only(self):
        result = self.run_cli(strict=False)
        self.assertEqual(result.returncode, 0)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "HOLD")
        self.assertFalse(report["release_authorized"])
        self.assertEqual(report["v1_scope"]["required_counts"]["NOT_RUN"], 12)


if __name__ == "__main__":
    unittest.main()
