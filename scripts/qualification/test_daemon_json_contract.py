"""Model-free security/meaning checks for authenticated daemon JSON inspectors."""

import json
import pathlib
import subprocess
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
from daemon_json_contract import absent_model, healthy, ready_model  # noqa: E402

INSPECT = ROOT / "daemon_json_contract.py"


class DaemonJsonContract(unittest.TestCase):
    def run_inspect(self, args, payload):
        return subprocess.run(
            [sys.executable, str(INSPECT), *args],
            input=payload, text=True, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, check=False, timeout=10,
        )

    def test_only_explicit_healthy_object_qualifies(self):
        cases = [
            ({"health": "healthy"}, True),
            ({"health": "degraded"}, False),
            ({"health": "unhealthy"}, False),
            ({"health": "Healthy"}, False),
            ({"status": "healthy"}, False),
            ({"health": True}, False),
            ({"health": ["healthy"]}, False),
            ([{"health": "healthy"}], False),
            ("healthy", False),
        ]
        for value, expected in cases:
            with self.subTest(payload=value):
                self.assertIs(healthy(value), expected)
                self.assertEqual(
                    self.run_inspect(["health"], json.dumps(value)).returncode,
                    0 if expected else 1,
                )

    def test_ready_model_must_match_name_and_state_in_models_array(self):
        cases = [
            ({"models": [{"name": "qwen", "state": "ready"}]}, True),
            ({"models": [{"name": "other-qwen", "state": "ready"}]}, False),
            ({"models": [{"name": "qwen", "state": "loading"}]}, False),
            ({"models": [{"name": "phi", "state": "ready", "note": "qwen"}]}, False),
            ({"models": [{"name": "qwen", "state": "Ready"}]}, False),
            ({"models": {"name": "qwen", "state": "ready"}}, False),
            ({"models": [{"state": "ready", "name": None}]}, False),
            ({"models": ["qwen"]}, False),
            ({"models": []}, False),
            ({"note": "qwen"}, False),
            ([{"models": [{"name": "qwen", "state": "ready"}]}], False),
        ]
        for value, expected in cases:
            with self.subTest(payload=value):
                self.assertIs(ready_model(value, "qwen"), expected)
                self.assertEqual(
                    self.run_inspect(["ready-model", "qwen"], json.dumps(value)).returncode,
                    0 if expected else 1,
                )

    def test_absent_model_needs_valid_registry_and_exact_absence(self):
        cases = [
            ({"models": []}, True),
            ({"models": [{"name": "qwen", "state": "ready"}]}, True),
            ({"models": [{"name": "fake", "state": "ready"}]}, False),
            ({"models": [{"name": "fake", "state": "loading"}]}, False),
            ({"models": [{"name": "fake", "state": "loaded_unverified"}]}, False),
            ({"models": [{"name": "other-fake", "state": "ready"}]}, True),
            ({"models": [{"name": "qwen", "state": "ready"}, {"name": "fake", "state": "error"}]}, False),
            ({"models": [{"state": "ready"}]}, False),
            ({"models": ["qwen"]}, False),
            ({"models": {"name": "qwen"}}, False),
            ({"status": "ok"}, False),
            ([{"models": []}], False),
            ("", False),
        ]
        for value, expected in cases:
            with self.subTest(payload=value):
                self.assertIs(absent_model(value, "fake"), expected)
                self.assertEqual(
                    self.run_inspect(["absent-model", "fake"], json.dumps(value)).returncode,
                    0 if expected else 1,
                )

    def test_model_id_decides_identity_and_name_is_only_the_file_stem(self):
        """The list `gg-core-cli models list --json` prints for --model-id qwen."""
        entry = {"model_id": "qwen", "name": "qwen2.5-0.5b-instruct-q4_k_m", "state": "ready"}
        self.assertTrue(ready_model({"models": [entry]}, "qwen"))
        self.assertFalse(ready_model({"models": [entry]}, entry["name"]))
        # A model registered as "fake" from rc-fake.gguf is present, not absent.
        fake = {"model_id": "fake", "name": "rc-fake", "state": "ready"}
        self.assertFalse(absent_model({"models": [fake]}, "fake"))
        self.assertTrue(absent_model({"models": [dict(fake, model_id="x", name="fake")]}, "fake"))
        # Two ONNX models share the stem of model.onnx; two equal ids are malformed.
        twins = [dict(entry, model_id=i, name="model") for i in ("a", "b")]
        self.assertTrue(ready_model({"models": twins}, "b"))
        self.assertFalse(ready_model({"models": [entry, dict(entry, name="other")]}, "qwen"))
        for bad in ("", 7):
            self.assertFalse(ready_model({"models": [dict(entry, model_id=bad)]}, "qwen"))

    def test_mixed_valid_and_malformed_registry_fails_closed(self):
        cases = [
            {"models": [{"name": "qwen", "state": "ready"}, {"name": 42, "state": "ready"}]},
            {"models": [{"name": "qwen", "state": "ready"}, {"name": "other"}]},
            {"models": [{"name": "qwen", "state": "ready"}, {"name": "other", "state": 1}]},
            {"models": [{"name": "qwen", "state": "ready"}, {"name": "qwen", "state": "loading"}]},
            {"models": [{"name": "qwen", "state": "ready"}, {"name": "other", "state": "ready"}, {"name": "other", "state": "error"}]},
            {"models": [{"name": "", "state": "ready"}]},
        ]
        for registry in cases:
            with self.subTest(registry=registry):
                self.assertFalse(ready_model(registry, "qwen"))
                self.assertFalse(absent_model(registry, "fake"))
                payload = json.dumps(registry)
                self.assertEqual(self.run_inspect(["ready-model", "qwen"], payload).returncode, 1)
                self.assertEqual(self.run_inspect(["absent-model", "fake"], payload).returncode, 1)

    def test_duplicate_keys_and_non_json_numbers_are_refused(self):
        for args, payload in (
            (["health"], '{"health":"unhealthy","health":"healthy"}'),
            (["ready-model", "qwen"], '{"models":[{"name":"qwen","name":"other","state":"ready"}]}'),
            (["ready-model", "qwen"], '{"models":[{"name":"qwen","state":"ready"}],"models":[]}'),
            (["health"], '{"health":"healthy","unused":NaN}'),
            (["absent-model", "fake"], '{"models":[],"ignored":Infinity}'),
        ):
            with self.subTest(args=args, payload=payload):
                self.assertEqual(self.run_inspect(args, payload).returncode, 1)

    def test_malformed_data_and_bad_usage_fail_closed(self):
        for args, payload in [
            (["health"], ""),
            (["health"], '{"health":'),
            (["ready-model", "qwen"], "not json"),
            (["ready-model"], '{"models":[]}'),
            (["ready-model", ""], '{"models":[]}'),
            (["absent-model", ""], '{"models":[]}'),
            (["absent-model", "fake"], "not json"),
            (["health", "extra"], '{"health":"healthy"}'),
            (["unknown"], '{"health":"healthy"}'),
        ]:
            with self.subTest(args=args, payload=payload):
                self.assertNotEqual(self.run_inspect(args, payload).returncode, 0)


if __name__ == "__main__":
    unittest.main()
