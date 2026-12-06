"""Typed evidence negative controls; no daemon or model required."""
import json
import subprocess
import unittest
from unittest.mock import patch
from types import SimpleNamespace

import journey_typed as typed
from journey_cli import JourneyError


def result(payload, rc=0):
    return subprocess.CompletedProcess([], rc, json.dumps(payload).encode(), b"")


class TypedEvidence(unittest.TestCase):
    def embedding(self):
        return {"kind": "embedding", "dimensions": 2, "vector": [0.25, -0.5]}

    def classifier(self):
        return {"kind": "classification", "label": "yes", "confidence": 0.8,
                "all_labels": [{"label": "yes", "confidence": 0.8},
                               {"label": "no", "confidence": 0.2}]}

    def test_valid_embedding(self):
        typed.validate_embedding(self.embedding(), 2)

    def test_embedding_rejects_malformed_values_and_kind(self):
        for bad in (None, [], dict(self.embedding(), kind="classification"),
                    dict(self.embedding(), dimensions=2.0),
                    dict(self.embedding(), vector="ab"),
                    dict(self.embedding(), vector=[1]),
                    dict(self.embedding(), vector=[True, 0]),
                    dict(self.embedding(), vector=["1", 0]),
                    dict(self.embedding(), vector=[float("nan"), 0]),
                    dict(self.embedding(), vector=[float("inf"), 0]),
                    dict(self.embedding(), vector=[10**400, 0])):
            with self.subTest(bad=bad), self.assertRaisesRegex(JourneyError, "embedding-shape"):
                typed.validate_embedding(bad, 2)

    def test_stdin_requires_full_embedding(self):
        j = SimpleNamespace(binary=None, env={}, spec={"onnx_embedding": {"id": "e", "path": "e.onnx", "dimensions": 2}})
        for payload in ({"dimensions": 2}, dict(self.embedding(), vector=["x", "y"])):
            with patch.object(typed, "load"), patch.object(typed, "require_embedding"), \
                    patch.object(typed, "unload"), patch.object(typed.cli, "invoke", return_value=result(payload)):
                with self.assertRaisesRegex(JourneyError, "embedding-shape"):
                    typed.typed_onnx(j)
        with patch.object(typed, "load"), patch.object(typed, "require_embedding"), \
                patch.object(typed, "unload") as unload, patch.object(typed.cli, "invoke", return_value=result(self.embedding())):
            typed.typed_onnx(j)
            unload.assert_called_once()

    def test_non_object_and_invalid_json_are_stable_failures(self):
        for payload in ([], None, "private-output"):
            with self.assertRaisesRegex(JourneyError, "embed-invalid-shape"):
                typed.decode_reply(result(payload), "embed")
        with self.assertRaisesRegex(JourneyError, "embed-invalid-json"):
            typed.decode_reply(subprocess.CompletedProcess([], 0, b"{bad", b""), "embed")
        with self.assertRaisesRegex(JourneyError, "embed-refused"):
            typed.decode_reply(result(self.embedding(), rc=1), "embed")

    def test_valid_classification(self):
        typed.validate_classification(self.classifier(), ["yes", "no"])

    def test_classifier_rejects_invalid_label_records(self):
        good = self.classifier()
        for records in (None, {}, [], [1], [good["all_labels"][0]] * 2,
                        good["all_labels"] + [good["all_labels"][0]],
                        [dict(label="yes", confidence=True), good["all_labels"][1]],
                        [dict(label="yes", confidence=float("nan")), good["all_labels"][1]],
                        [dict(label="yes", confidence=1.1), good["all_labels"][1]],
                        [dict(label="other", confidence=0.8), good["all_labels"][1]]):
            with self.subTest(records=records), self.assertRaisesRegex(JourneyError, "classification-shape"):
                typed.validate_classification(dict(good, all_labels=records), ["yes", "no"])

    def test_classifier_rejects_inconsistent_top_score(self):
        good = self.classifier()
        for bad in (dict(good, confidence=True), dict(good, confidence=0.7),
                    dict(good, confidence=float("inf")), dict(good, label="no", confidence=0.2),
                    dict(good, label=[])):
            with self.subTest(bad=bad), self.assertRaisesRegex(JourneyError, "classification-top-label"):
                typed.validate_classification(bad, ["yes", "no"])


if __name__ == "__main__":
    unittest.main()
