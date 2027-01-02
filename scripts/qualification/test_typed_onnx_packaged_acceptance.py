"""Pure acceptance-probe regressions. No models, daemon, or network needed."""
import contextlib
import hashlib
import io
import json
import os
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import typed_onnx_packaged_acceptance as a
from typed_onnx_readiness import typed_models_ready


class TestAcceptanceProbe(unittest.TestCase):
    def test_distinct_handles_must_supply_required_capabilities(self):
        both = dict(handle_id=1, state="ready", capabilities=["embedding", "text_classification"])
        other = dict(handle_id=2, state="ready", capabilities=[])
        self.assertFalse(typed_models_ready(json.dumps({"models": [both, other]})))
        other["capabilities"] = ["embedding"]
        self.assertTrue(typed_models_ready(json.dumps({"models": [both, other]})))

    def test_version_needs_exact_feature_membership(self):
        for features in ("no-onnx", {"onnx": True}, ["onnx", 5], None):
            value = json.dumps({"commit": "a"*40, "features": features}).encode()
            with self.subTest(features=features), patch.object(
                a, "invoke", return_value=subprocess.CompletedProcess([], 0, value)
            ), self.assertRaises(a.AcceptanceError):
                a.verify_version(None, {}, "a"*40)

    def test_ambiguous_output_not_accepted(self):
        for raw in (b'{"kind":"invalid","kind":"embedding"}', b'{"score":NaN}',
                    b'{"x":{"score":0,"score":1}}', b'['*3000+b']'*3000):
            response = subprocess.CompletedProcess([], 0, raw)
            with self.subTest(prefix=raw[:8]), patch.object(
                a, "invoke", return_value=response
            ), self.assertRaises(a.AcceptanceError):
                a.typed(None, {}, "embed", "model", "test")

    def test_refusal_rejects_output_usage_exit_and_signal(self):
        for code, output in [(1, b"partial"), (2, b""), (-9, b"")]:
            refused = subprocess.CompletedProcess([], code, output, b"invalid handshake token")
            with self.subTest(code=code), self.assertRaises(a.AcceptanceError):
                a.required_refusal(refused, "invalid handshake token", "wrong-auth")

    def test_embedding_requires_positive_integer_dimensions(self):
        for actual, expected in [(384.0, 384), (True, 1), (0, 0)]:
            reply = {"kind": "embedding", "dimensions": actual,
                     "vector": [0.5] * expected}
            with self.subTest(actual=actual), self.assertRaisesRegex(
                a.AcceptanceError, "embedding-dimensions"
            ):
                a.finite_vector(reply, expected)

    def test_typed_readiness_refuses_merely_responsive_daemon(self):
        embed = {"handle_id": 1, "state": "ready", "capabilities": ["embedding"]}
        classifier = {"handle_id": 2, "state": "ready",
                      "capabilities": ["text_classification"]}
        self.assertFalse(typed_models_ready(json.dumps({"models": []}).encode()))
        self.assertFalse(typed_models_ready(json.dumps({"models": [embed]}).encode()))
        self.assertFalse(typed_models_ready(json.dumps({"models": [
            embed, dict(classifier, state="loading")
        ]}).encode()))
        self.assertTrue(typed_models_ready(json.dumps({"models": [
            embed, classifier
        ]}).encode()))

    def test_typed_readiness_fails_closed_on_malformed_listing(self):
        good = [{"handle_id": 1, "state": "ready", "capabilities": ["embedding"]},
                {"handle_id": 2, "state": "ready",
                 "capabilities": ["text_classification"]}]
        for payload in (b"not-json", b"[]", b"{}", b'{"models":{}}',
                        json.dumps({"models": [None]}).encode(),
                        json.dumps({"models": [dict(good[0], handle_id=True), good[1]]}).encode(),
                        json.dumps({"models": [good[0], dict(good[1], handle_id=1)]}).encode(),
                        json.dumps({"models": [dict(good[0], capabilities=[True]), good[1]]}).encode()):
            with self.subTest(payload=payload[:60]):
                with self.assertRaises(ValueError):
                    typed_models_ready(payload)

    def test_hash_and_stage_containment(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            model = root / "model.onnx"
            model.write_bytes(b"sample-weights")
            digest = hashlib.sha256(b"sample-weights").hexdigest()
            self.assertEqual(a.checked_file(root, "model.onnx", digest), model.resolve(strict=True))
            with self.assertRaises(a.AcceptanceError):
                a.checked_file(root, "../outside", digest)
            with self.assertRaises(a.AcceptanceError):
                a.checked_file(root, "model.onnx", "0" * 64)
            with self.assertRaises(a.AcceptanceError):
                a.checked_file(root, "model.onnx", "INVALID")

    def test_embedding_contract_refuses_wrong_or_nonfinite_values(self):
        v = a.finite_vector({"kind": "embedding", "dimensions": 384,
                             "vector": [0.25] * 384})
        self.assertEqual(len(v), 384)
        for bad in (float("nan"), float("inf"), True, "not a number"):
            vector = [0.25] * 383 + [bad]
            with self.assertRaises(a.AcceptanceError):
                a.finite_vector({"kind": "embedding", "dimensions": 384, "vector": vector})
        with self.assertRaises(a.AcceptanceError):
            a.finite_vector({"kind": "embedding", "dimensions": 383,
                             "vector": [0.25] * 383})

    def test_semantic_similarity_and_classification(self):
        self.assertAlmostEqual(a.cosine([1.0, 0.0], [1.0, 0.0]), 1.0)
        self.assertLess(a.cosine([1.0, 0.0], [0.0, 1.0]), 0.01)
        with self.assertRaises(a.AcceptanceError):
            a.cosine([0.0, 0.0], [1.0, 0.0])
        a.expected_classification({"kind": "classification", "label": "POSITIVE",
                                   "confidence": 0.97}, "POSITIVE")
        for wrong in (None, True, float("nan"), 1.2):
            with self.assertRaises(a.AcceptanceError):
                a.expected_classification({"kind": "classification", "label": "POSITIVE",
                                           "confidence": wrong}, "POSITIVE")
        with self.assertRaises(a.AcceptanceError):
            a.expected_classification({"kind": "classification", "label": "NEGATIVE",
                                       "confidence": 0.91}, "POSITIVE")

    def test_negative_cases_require_specific_error_evidence(self):
        a.required_refusal(subprocess.CompletedProcess([], 1, b"", b"invalid handshake token"),
                           "invalid handshake token", "wrong-auth")
        with self.assertRaises(a.AcceptanceError):
            a.required_refusal(subprocess.CompletedProcess([], 1, b"", b"connection refused"),
                               "invalid handshake token", "wrong-auth")
        with self.assertRaises(a.AcceptanceError):
            a.required_refusal(subprocess.CompletedProcess([], 0, b"", b"not supported"),
                               "not supported", "wrong-task")

    def test_fail_closed_receipt_with_bad_spec(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            spec = root / "bad.json"
            spec.write_text(json.dumps({"source_commit": "bad"}), encoding="utf-8")
            out = root / "receipt.json"
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(a.main(["--stage", t, "--spec", str(spec), "--receipt", str(out)]), 1)
            receipt = json.loads(out.read_text(encoding="utf-8"))
            self.assertEqual(receipt["status"], "FAIL")
            self.assertEqual(receipt["error_code"], "invalid-source-commit")
            self.assertNotIn("auth", str(receipt).lower())


class TestOutputAndInputCustody(unittest.TestCase):
    def fixture(self, root):
        binary = root / "gg-core-cli"
        binary.write_bytes(b"synthetic executable fixture")
        spec = {"source_commit": "a"*40, "binary": binary.name,
                "binary_sha256": a.sha256_file(binary)}
        for task in ("embedding", "classification"):
            directory = root / task
            directory.mkdir()
            entry = {"id": task, "revision": "fixture", "license": "fixture"}
            for field, filename in (("model", "model.onnx"), ("tokenizer", "tokenizer.json"),
                                    ("manifest", "manifest.json")):
                path = directory / filename
                if field == "manifest":
                    doc = {"model_id": task, "name": task, "version": "1.0", "license": "fixture",
                           "architecture": "onnx", "sha256": entry["model_sha256"],
                           "size_bytes": (directory / "model.onnx").stat().st_size,
                           "capabilities": ["embedding" if task == "embedding" else "text_classification"]}
                    if task == "classification":
                        doc["labels"] = ["NEGATIVE", "POSITIVE"]
                    path.write_text(json.dumps(doc), encoding="utf-8")
                else:
                    path.write_bytes((task + field).encode())
                entry[field] = path.relative_to(root).as_posix()
                entry[field + "_sha256"] = a.sha256_file(path)
            spec[task] = entry
        spec_path = root / "spec.json"
        spec_path.write_text(json.dumps(spec), encoding="utf-8")
        return binary, spec, spec_path

    def argv(self, root, spec, receipt, *extra):
        return ["--stage", str(root), "--spec", str(spec), "--receipt", str(receipt), *extra]

    def test_main_pass_receipt_binds_every_verified_input_and_log_arg(self):
        with tempfile.TemporaryDirectory() as t, contextlib.redirect_stdout(io.StringIO()):
            root = Path(t)
            binary, spec, spec_path = self.fixture(root)
            out, log = root / "receipt.json", root / "daemon.log"
            with patch.object(a, "run_checks", return_value={"synthetic": "pass"}) as run:
                self.assertEqual(a.main(self.argv(root, spec_path, out, "--stress",
                                                 "--daemon-log", str(log))), 0)
            run.assert_called_once_with(binary.resolve(), spec, root.resolve(), 180, True, log, out)
            r = json.loads(out.read_text(encoding="utf-8"))
            self.assertEqual(r["status"], "PASS")
            self.assertEqual(r["inputs"], {
                "spec_sha256": a.sha256_file(spec_path),
                "binary_sha256": spec["binary_sha256"],
                "models": {task: {key: spec[task][key] for key in
                                  ("model_sha256", "tokenizer_sha256", "manifest_sha256")}
                           for task in ("embedding", "classification")},
            })
            self.assertEqual(r["runtime_custody"]["custody"], "unqualified-diagnostic")
            self.assertNotIn(str(root), json.dumps(r))

    def test_receipt_cannot_replace_any_existing_input_or_prior_receipt(self):
        with tempfile.TemporaryDirectory() as t, contextlib.redirect_stdout(io.StringIO()):
            root = Path(t)
            binary, spec, spec_path = self.fixture(root)
            model = root / spec["embedding"]["model"]
            prior = root / "prior.json"
            prior.write_bytes(b"earlier evidence")
            for path in (binary, spec_path, model, prior):
                before = path.read_bytes()
                with self.subTest(path=path.name), patch.object(a, "run_checks") as run:
                    self.assertEqual(a.main(self.argv(root, spec_path, path)), 1)
                    run.assert_not_called()
                    self.assertEqual(path.read_bytes(), before)

    def test_hardlink_alias_refuses_output_without_modification(self):
        with tempfile.TemporaryDirectory() as t, contextlib.redirect_stdout(io.StringIO()):
            root = Path(t)
            _, spec, spec_path = self.fixture(root)
            original = root / spec["classification"]["model"]
            alias = root / "alias.json"
            try:
                os.link(original, alias)
            except OSError:
                self.skipTest("hardlink unsupported in this fixture environment")
            before = original.read_bytes()
            self.assertEqual(a.main(self.argv(root, spec_path, alias)), 1)
            with self.assertRaisesRegex(a.AcceptanceError, "daemon-log-already-exists"):
                a.new_daemon_log(alias, root / "receipt.json")
            self.assertEqual(original.read_bytes(), before)

    def test_daemon_log_existing_model_never_launches_or_changes_input(self):
        with tempfile.TemporaryDirectory() as t, contextlib.redirect_stdout(io.StringIO()):
            root = Path(t)
            _, spec, spec_path = self.fixture(root)
            model = root / spec["embedding"]["model"]
            before = model.read_bytes()
            out = root / "receipt.json"
            with patch.object(a, "verify_version"), patch.object(a.subprocess, "Popen") as launch:
                self.assertEqual(a.main(self.argv(root, spec_path, out, "--daemon-log", str(model))), 1)
            launch.assert_not_called()
            self.assertEqual(model.read_bytes(), before)
            self.assertEqual(json.loads(out.read_text())["error_code"], "daemon-log-already-exists")

    def test_log_path_cannot_be_receipt_and_fresh_log_is_exclusive(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            log = root / "daemon.log"
            with self.assertRaisesRegex(a.AcceptanceError, "daemon-log-is-receipt"):
                a.new_daemon_log(log, log)
            with a.new_daemon_log(log, root / "receipt.json") as stream:
                stream.write(b"original")
            with self.assertRaisesRegex(a.AcceptanceError, "daemon-log-already-exists"):
                a.new_daemon_log(log, root / "receipt.json")
            self.assertEqual(log.read_bytes(), b"original")

    def test_run_checks_records_log_and_fails_if_token_appears(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            binary, spec, _ = self.fixture(root)
            log = root / "daemon.log"
            proc = Mock()
            proc.poll.return_value = 0
            def launch(*args, **kwargs):
                self.assertIs(kwargs["stdout"], kwargs["stderr"])
                kwargs["stdout"].write(kwargs["env"]["CORE_AUTH_TOKEN"].encode())
                return proc
            with patch.object(a, "verify_version"), patch.object(a.subprocess, "Popen", side_effect=launch), \
                 patch.object(a, "wait_typed_ready", return_value=None), \
                 patch.object(a, "exercise_models", return_value={"synthetic": "pass"}):
                with self.assertRaisesRegex(a.JourneyError, "daemon-log-holds-token"):
                    a.run_checks(binary, spec, root, 1, daemon_log=log, receipt=root / "receipt.json")

    def test_exercise_wrong_auth_requires_daemon_reason_not_generic_cli_prefix(self):
        spec = {"embedding": {"id": "embed"}, "classification": {"id": "classify"}}
        e1 = {"kind": "embedding", "dimensions": 384, "vector": [1, 0] + [0]*382}
        e2 = {"kind": "embedding", "dimensions": 384, "vector": [0, 1] + [0]*382}
        positive = {"kind": "classification", "label": "POSITIVE", "confidence": 1}
        negative = {"kind": "classification", "label": "NEGATIVE", "confidence": 1}
        for phrase, good in ((b"authentication failed: capacity limit reached", False),
                             (b"authentication failed: Invalid handshake token", True)):
            with self.subTest(phrase=phrase), patch.object(a, "typed", side_effect=[
                e1, e1, e2, positive, negative, e1
            ]), patch.object(a, "invoke", side_effect=[
                subprocess.CompletedProcess([], 1, b"", b"not supported"),
                subprocess.CompletedProcess([], 1, b"", phrase)
            ]), patch.object(a, "unauthenticated_refused"):
                if good:
                    self.assertEqual(a.exercise_models(None, {}, spec)["wrong_auth"], "pass")
                else:
                    with self.assertRaisesRegex(a.AcceptanceError, "wrong-auth-refusal-not-proven"):
                        a.exercise_models(None, {}, spec)


if __name__ == "__main__":
    unittest.main()
