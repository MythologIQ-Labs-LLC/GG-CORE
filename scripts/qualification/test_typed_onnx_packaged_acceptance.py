"""Pure acceptance-probe regressions. No models, daemon, or network needed."""
import contextlib
import hashlib
import io
import json
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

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


if __name__ == "__main__":
    unittest.main()
