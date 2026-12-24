"""Fail-closed, model-free assertions for #114 conformance inventory."""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

PATH = Path(__file__).with_name("conformance_receipts.py")
SPEC = importlib.util.spec_from_file_location("conformance_receipts", PATH)
assert SPEC and SPEC.loader
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)
MANIFEST = json.loads(Path(__file__).with_name("conformance_inventory.json").read_text())
SOURCE = "a" * 40


def assertion(case, status="PASS", **kwargs):
    return {
        "id": case["id"], "source_sha": SOURCE, "status": status,
        "platform": "linux" if case["platform"] == "any" else case["platform"],
        "features": case["features"], **kwargs,
    }


class ConformanceReceiptTests(unittest.TestCase):
    def test_v1_platform_inventory(self):
        expanded = mod.platform_matrix(MANIFEST)
        cases = mod.validate_manifest(expanded)
        self.assertFalse(any(r["platform"] == "any" for r in cases.values()))
        for os_name in ("windows", "linux", "macos"):
            installed = {r["interface"] for r in cases.values()
                         if r["platform"] == os_name and r["tier"] == "installed"}
            self.assertEqual(installed, {"embedded_rust", "ffi", "python", "cli", "ipc"})
        self.assertIn("rust_external_v1", mod.validate_manifest(MANIFEST))
        row = assertion(cases["rust_external_v1_windows"], evidence_ref="synthetic")
        result = mod.report(expanded, [row], SOURCE)
        states = {r["id"]: r["status"] for r in result["cases"]}
        self.assertEqual(states["rust_external_v1_windows"], "RECORDED_PASS")
        self.assertEqual(states["rust_external_v1_linux"], "NOT_RUN")
        self.assertEqual(states["rust_external_v1_macos"], "NOT_RUN")
        with self.assertRaisesRegex(ValueError, "wrong platform"):
            mod.report(expanded, [dict(row, platform="linux")], SOURCE)
        with self.assertRaisesRegex(ValueError, "unknown case"):
            mod.report(expanded, [dict(row, id="rust_external_v1")], SOURCE)

    def test_v1_matrix_cli(self):
        args = [sys.executable, "-I", str(PATH), "--source-sha", SOURCE,
                "--platform-matrix", "--fail-on-incomplete"]
        run = subprocess.run(args, capture_output=True, text=True)
        self.assertEqual(run.returncode, 1, run.stderr)
        report = json.loads(run.stdout)
        self.assertEqual(report["status"], "HOLD")
        self.assertEqual(report["counts"]["NOT_RUN"], len(report["cases"]))

    def test_inventory_has_no_implicit_pass_or_duplicate(self):
        cases = mod.validate_manifest(MANIFEST)
        self.assertGreaterEqual(len(cases), 7)
        self.assertTrue(any(c["tier"] == "installed" for c in cases.values()))
        self.assertTrue(any(c["model_required"] for c in cases.values()))
        report = mod.report(MANIFEST, [], SOURCE)
        self.assertEqual(report["counts"]["NOT_RUN"], len(cases))
        self.assertEqual(report["counts"]["RECORDED_PASS"], 0)
        self.assertEqual((report["status"], report["release_authorized"],
                          report["evidence_attested"]), ("HOLD", False, False))

    def test_source_evidence_is_recorded_not_independently_verified(self):
        case = MANIFEST["cases"][0]
        r = mod.report(MANIFEST, [assertion(case, evidence_ref="ci-source-log")], SOURCE)
        self.assertEqual(r["counts"]["RECORDED_PASS"], 1)
        self.assertEqual(r["status"], "HOLD")
        self.assertEqual(r["cases"][0]["interface"], case["interface"])
        self.assertFalse(r["release_authorized"])
        self.assertFalse(r["evidence_attested"])

    def test_stale_head_unknown_id_and_duplicate_evidence_refused(self):
        case = MANIFEST["cases"][0]
        item = assertion(case, evidence_ref="ci-source-log")
        for bad in [
            dict(item, source_sha="b" * 40),
            dict(item, id="nonexistent"),
            dict(item, status="green"),
            dict(item, features=["gguf"]),
        ]:
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    mod.report(MANIFEST, [bad], SOURCE)
        with self.assertRaisesRegex(ValueError, "duplicate evidence"):
            mod.report(MANIFEST, [item, item], SOURCE)

    def test_installed_pass_requires_real_binary_and_matching_digest(self):
        case = next(c for c in MANIFEST["cases"] if c["tier"] == "installed")
        item = assertion(case, evidence_ref="local-installed-receipt")
        with self.assertRaisesRegex(ValueError, "binary"):
            mod.report(MANIFEST, [item], SOURCE)
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp, "dummy.exe")
            binary.write_bytes(b"isolated test bytes only")
            item.update(binary_path=str(binary),
                        binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest())
            if case["model_required"]:
                model = Path(tmp, "fixture.gguf")
                model.write_bytes(b"fake test fixture")
                item.update(model_path=str(model),
                            model_sha256=hashlib.sha256(model.read_bytes()).hexdigest())
                if case["tier"] == "installed":
                    with self.assertRaisesRegex(ValueError, "license review"):
                        mod.report(MANIFEST, [item], SOURCE)
                    item["model_license_ref"] = "owner-reviewed-model-fixture-license"
            r = mod.report(MANIFEST, [item], SOURCE)
            self.assertEqual(r["counts"]["RECORDED_PASS"], 1)
            self.assertEqual(r["status"], "HOLD")
            entry = next(x for x in r["cases"] if x["id"] == case["id"])
            self.assertEqual(entry["binary_sha256"], item["binary_sha256"])
            self.assertEqual(entry["model_sha256"], item.get("model_sha256"))
            binary.write_bytes(b"tampered after receipt")
            with self.assertRaisesRegex(ValueError, "content hash mismatch"):
                mod.report(MANIFEST, [item], SOURCE)

    def test_model_required_refuses_missing_and_forged_model(self):
        case = next(c for c in MANIFEST["cases"]
                    if c["tier"] == "source" and c["model_required"])
        item = assertion(case, evidence_ref="model-fixture-source-test")
        with self.assertRaisesRegex(ValueError, "model"):
            mod.report(MANIFEST, [item], SOURCE)
        with tempfile.TemporaryDirectory() as tmp:
            model = Path(tmp, "fixture.bin")
            model.write_bytes(b"fixture")
            item.update(model_path=str(model), model_sha256="0" * 64)
            with self.assertRaisesRegex(ValueError, "content hash mismatch"):
                mod.report(MANIFEST, [item], SOURCE)

    def test_unsupported_requires_explicit_owner_reference_and_never_passes(self):
        case = MANIFEST["cases"][0]
        bad = assertion(case, status="UNSUPPORTED")
        with self.assertRaisesRegex(ValueError, "owner disposition"):
            mod.report(MANIFEST, [bad], SOURCE)
        good = dict(bad, owner_decision_ref="owner-reviewed-scope-record")
        r = mod.report(MANIFEST, [good], SOURCE)
        self.assertEqual(r["counts"]["UNSUPPORTED"], 1)
        self.assertEqual(r["counts"]["RECORDED_PASS"], 0)
        self.assertEqual(r["cases"][0]["owner_decision_ref"], good["owner_decision_ref"])
        self.assertEqual(r["status"], "HOLD")

    def test_wrong_platform_and_invalid_manifest_fail_closed(self):
        case = next(c for c in MANIFEST["cases"] if c["platform"] == "windows")
        with self.assertRaisesRegex(ValueError, "wrong platform"):
            mod.report(MANIFEST, [assertion(case, platform="linux", status="NOT_RUN")], SOURCE)
        with self.assertRaisesRegex(ValueError, "duplicate case ID"):
            mod.validate_manifest({"schema_version": 1,
                                   "cases": [MANIFEST["cases"][0]] * 2})
        with self.assertRaises(ValueError):
            mod.report(MANIFEST, [], "short")
        with self.assertRaisesRegex(ValueError, "manifest must be"):
            mod.validate_manifest([])
        with self.assertRaisesRegex(ValueError, "actual platform"):
            mod.report(MANIFEST,
                       [assertion(case, platform=[], status="NOT_RUN")], SOURCE)

    def test_cli_strict_fails_unrun_without_fabricating_green(self):
        base = [sys.executable, "-I", str(PATH), "--source-sha", SOURCE]
        call = subprocess.run(base, capture_output=True, text=True, check=False)
        self.assertEqual(call.returncode, 0, call.stderr)
        receipt = json.loads(call.stdout)
        self.assertEqual(receipt["status"], "HOLD")
        strict = subprocess.run(base + ["--fail-on-incomplete"],
                                capture_output=True, text=True, check=False)
        self.assertEqual(strict.returncode, 1, strict.stderr)
        self.assertEqual(json.loads(strict.stdout)["status"], "HOLD")


    def test_schema_version_and_manifest_platform_are_strict(self):
        for value in (True, 1.0, "1", None):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "schema_version"):
                mod.validate_manifest(dict(MANIFEST, schema_version=value))
        for value in ([], {}, None, True):
            case = dict(MANIFEST["cases"][0], platform=value)
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "invalid platform"):
                mod.validate_manifest(dict(MANIFEST, cases=[case]))

    def test_cli_refuses_ambiguous_json_without_receipt(self):
        case = MANIFEST["cases"][0]
        item = assertion(case, evidence_ref="synthetic")
        base = [sys.executable, "-I", str(PATH), "--source-sha", SOURCE]
        raw = json.dumps(item)
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp, "evidence.json")
            manifest = Path(tmp, "manifest.json")
            manifest.write_text(json.dumps(MANIFEST).replace('"schema_version": 1',
                                                              '"schema_version": 2, "schema_version": 1'))
            call = subprocess.run(base + ["--manifest", str(manifest)], capture_output=True, text=True)
            self.assertNotEqual(call.returncode, 0)
            self.assertEqual(call.stdout, "")
            self.assertIn("duplicate JSON key", call.stderr)
            for bad, diagnostic in [
                (raw.replace('"status": "PASS"', '"status": "FAIL", "status": "PASS"'), "duplicate JSON key"),
                (raw[:-1] + ', "extra": {"a": 1, "a": 2}}', "duplicate JSON key"),
                (raw[:-1] + ', "extra": NaN}', "non-JSON numeric constant"),
                (raw[:-1] + ', "extra": Infinity}', "non-JSON numeric constant"),
                (raw[:-1] + ', "extra": 1e999}', "non-finite JSON number"),
            ]:
                with self.subTest(bad=bad):
                    evidence.write_text("[" + bad + "]")
                    call = subprocess.run(base + ["--evidence", str(evidence)], capture_output=True, text=True)
                    self.assertNotEqual(call.returncode, 0)
                    self.assertEqual(call.stdout, "")
                    self.assertIn(diagnostic, call.stderr)

    def test_optional_pass_hashes_are_checked_not_just_echoed(self):
        item = assertion(MANIFEST["cases"][0], evidence_ref="synthetic")
        for kind in ("binary", "model"):
            with tempfile.TemporaryDirectory() as tmp:
                artifact = Path(tmp, "fixture.bin")
                artifact.write_bytes(b"synthetic")
                digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
                for extra in ({kind + "_sha256": digest}, {kind + "_path": str(artifact)},
                              {kind + "_path": str(artifact), kind + "_sha256": "0" * 64}):
                    with self.subTest(kind=kind, extra=extra), self.assertRaises(ValueError):
                        mod.report(MANIFEST, [dict(item, **extra)], SOURCE)
                good = dict(item, **{kind + "_path": str(artifact), kind + "_sha256": digest})
                result = mod.report(MANIFEST, [good], SOURCE)
                self.assertEqual(result["cases"][0][kind + "_sha256"], digest)
                self.assertFalse(result["evidence_attested"])
                self.assertFalse(result["release_authorized"])

    def test_non_string_reference_is_refused_for_every_status(self):
        case = MANIFEST["cases"][0]
        for status in ("PASS", "FAIL", "NOT_RUN", "UNSUPPORTED"):
            for key in ("evidence_ref", "model_license_ref", "owner_decision_ref"):
                item = assertion(case, status=status, evidence_ref="synthetic",
                                 owner_decision_ref="synthetic decision")
                item[key] = {"invalid": "reference"}
                with self.subTest(status=status, key=key), self.assertRaisesRegex(ValueError, "invalid reference"):
                    mod.report(MANIFEST, [item], SOURCE)

if __name__ == "__main__":
    unittest.main()
