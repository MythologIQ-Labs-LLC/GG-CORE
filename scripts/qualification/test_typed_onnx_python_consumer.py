"""Synthetic custody and embedded consumer contract controls; no SDK/model."""
import contextlib
import hashlib
import importlib.machinery
import io
import json
from pathlib import Path
import sys
import tempfile
import types
import unittest
from unittest.mock import patch
import zipfile

from python_wheel_custody import CustodyError, verify_wheel
import typed_onnx_python_consumer as probe
from typed_onnx_packaged_acceptance import AcceptanceError


class WheelTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.wheel = self.root / "fixture.whl"
        self.install = self.root / "site-packages"
        self.install.mkdir()
        self.ext = "gg_core/_core" + importlib.machinery.EXTENSION_SUFFIXES[0]
        self.files = {
            "gg_core/__init__.py": b"example synthetic source",
            self.ext: b"synthetic native bytes, never executed",
            "gg_core/_core.pyi": b"synthetic stubs",
            "gg_core.libs/dependency.dll": b"synthetic dependency",
        }
        for name, data in self.files.items():
            target = self.install / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)

    def make_wheel(self, extra=()):
        with zipfile.ZipFile(self.wheel, "w") as archive:
            for name, data in self.files.items():
                archive.writestr(name, data)
            archive.writestr("gg_core-1.0.0.dist-info/METADATA", b"Name: gg-core")
            for name, data in extra:
                archive.writestr(name, data)
        return hashlib.sha256(self.wheel.read_bytes()).hexdigest()

    def test_exact_installed_bytes(self):
        digest = self.make_wheel()
        custody, extension = verify_wheel(self.wheel, digest, self.install)
        self.assertEqual(extension, self.ext)
        self.assertEqual(custody["native_module_sha256"], hashlib.sha256(self.files[self.ext]).hexdigest())
        self.assertEqual(custody["package_file_count"], len(self.files))
        self.assertEqual(verify_wheel(self.wheel, digest, self.install), (custody, extension))

    def test_wrong_wheel_digest(self):
        self.make_wheel()
        with self.assertRaisesRegex(CustodyError, "wheel-sha-mismatch"):
            verify_wheel(self.wheel, "0"*64, self.install)

    def test_wrong_native_bytes(self):
        digest = self.make_wheel()
        (self.install / self.ext).write_bytes(b"x" * len(self.files[self.ext]))
        with self.assertRaisesRegex(CustodyError, "inventory-mismatch"):
            verify_wheel(self.wheel, digest, self.install)

    def test_missing_dependency(self):
        digest = self.make_wheel()
        (self.install / "gg_core.libs/dependency.dll").unlink()
        with self.assertRaisesRegex(CustodyError, "inventory-mismatch"):
            verify_wheel(self.wheel, digest, self.install)

    def test_extra_bytecode_refused(self):
        digest = self.make_wheel()
        (self.install / "gg_core/__pycache__").mkdir()
        (self.install / "gg_core/__pycache__/__init__.pyc").write_bytes(b"not part of wheel")
        with self.assertRaisesRegex(CustodyError, "inventory-mismatch"):
            verify_wheel(self.wheel, digest, self.install)

    def test_case_alias_archive_refused(self):
        digest = self.make_wheel([("GG_CORE/__INIT__.PY", b"alias")])
        with self.assertRaises(CustodyError):
            verify_wheel(self.wheel, digest, self.install)

    def test_unsupported_archive_layout(self):
        for extra in ("gg_core/../escape", "gg_core/aux.txt", "gg_core/payload:stream",
                      "gg_core/file.", "otherpkg/__init__.py", "gg_core/__pycache__/x.pyc"):
            with self.subTest(extra=extra):
                digest = self.make_wheel([(extra, b"x")])
                with self.assertRaises(CustodyError):
                    verify_wheel(self.wheel, digest, self.install)

    def test_installed_symlink_refused_even_same_bytes(self):
        digest = self.make_wheel()
        path = self.install / self.ext
        target = self.root / "same-bytes"
        path.rename(target)
        try:
            path.symlink_to(target)
        except (OSError, NotImplementedError):
            self.skipTest("executor lacks symbolic link capability")
        with self.assertRaisesRegex(CustodyError, "wheel-installed-layout"):
            verify_wheel(self.wheel, digest, self.install)


class InferenceError(Exception):
    pass


class FakeSession:
    def __init__(self, rt):
        self.rt = rt

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def load_model(self, path):
        name = Path(path).stem
        self.rt.load_calls.append(name)
        self.rt.loaded.add(name)
        return len(self.rt.load_calls)

    def unload_model(self, name):
        if self.rt.fault != "unload-noop":
            self.rt.loaded.remove(name)


class FakeRuntime:
    fault = None
    last = None

    def __init__(self, auth_token, base_path):
        self.loaded = set()
        self.load_calls = []
        self.calls = []
        type(self).last = self

    def model_count(self):
        return len(self.loaded)

    def is_healthy(self):
        return True

    def session(self):
        return FakeSession(self)

    def embed(self, model, value, timeout_ms=None):
        self.calls.append(("embed", model, type(value), timeout_ms))
        if not isinstance(value, (str, list, tuple)):
            raise TypeError("text must be a str or a list of str")
        rows = [value] if type(value) is str else value
        if any(type(x) is not str for x in rows):
            raise TypeError("text must be a str or a list of str")
        if any(probe.INJECTION in x for x in rows):
            if self.fault == "wrong-security-reason":
                raise InferenceError("unrelated error")
            raise InferenceError("security policy")
        if self.fault != "accept-refusal":
            if any(len(x.encode()) > 65536 for x in rows):
                raise InferenceError("text exceeds maximum size")
            if any(not x for x in rows):
                raise InferenceError("text cannot be empty")
            if not 1 <= len(rows) <= 32:
                raise InferenceError("batch size must be in")
            if timeout_ms == 0:
                raise InferenceError("timeout_ms must be > 0")
            if model not in self.loaded:
                raise InferenceError("Model not loaded")
            if model != "embedder":
                raise InferenceError("requested task is not supported")
        vectors = []
        for text in rows:
            first = 1.0 if text == probe.TEXTS[0] else 0.8 if text == probe.TEXTS[1] else 0.0
            v = [first, (1-first*first)**0.5] + [0.0] * 382
            if self.fault == "zero-vector":
                v = [0.0]*384
            if self.fault == "nan-vector":
                v[0] = float("nan")
            vectors.append(v)
        if type(value) is str:
            return vectors[0] if vectors else [1.0] + [0.0]*383
        if self.fault == "batch-reordered":
            vectors.reverse()
        if self.fault == "batch-truncated" and len(vectors) == 32:
            vectors = vectors[:-1]
        return vectors

    def classify(self, model, text, timeout_ms=None):
        self.calls.append(("classify", model, type(text), timeout_ms))
        if probe.INJECTION in text:
            raise InferenceError("security policy")
        if model not in self.loaded:
            raise InferenceError("Model not loaded")
        if model != "classifier":
            raise InferenceError("requested task is not supported")
        label = "NEGATIVE" if "hated" in text else "POSITIVE"
        if self.fault == "wrong-label":
            label = "NEGATIVE" if label == "POSITIVE" else "POSITIVE"
        second = "NEGATIVE" if label == "POSITIVE" else "POSITIVE"
        if self.fault == "duplicate-label":
            second = label
        return {"label": label, "confidence": 0.9,
                "all_labels": [(label, 0.9), (second, 0.1)]}


class FunctionalTests(unittest.TestCase):
    def setUp(self):
        FakeRuntime.fault = None
        self.sdk = types.SimpleNamespace(Runtime=FakeRuntime, InferenceError=InferenceError)
        self.spec = {"embedding": {"id": "embedder", "model": "models/embedder.onnx"},
                     "classification": {"id": "classifier", "model": "models/classifier.onnx"}}

    def test_full_consumer_contract(self):
        checks = probe.exercise(self.sdk, self.spec, Path("."))
        self.assertEqual(checks, {"embedding_single_batch_and_boundary": "PASS",
                                  "both_semantic_classifications": "PASS",
                                  "typed_refusals": 16,
                                  "unload_stale_refusal_reload_final_empty": "PASS"})
        self.assertEqual(FakeRuntime.last.load_calls, ["embedder", "classifier"] * 2)
        self.assertFalse(FakeRuntime.last.loaded)

    def test_deliberate_failures(self):
        faults = {
            "zero-vector": "embedding-norm", "nan-vector": "embedding-shape",
            "batch-reordered": "batch-order-or-single-parity",
            "batch-truncated": "batch-count", "wrong-label": "classification-label-or-confidence",
            "duplicate-label": "classification-label-set",
            "accept-refusal": "empty-text-not-refused", "wrong-security-reason": "-reason",
            "unload-noop": "empty-after-unload",
        }
        for fault, code in faults.items():
            with self.subTest(fault=fault):
                FakeRuntime.fault = fault
                with self.assertRaisesRegex(AcceptanceError, code):
                    probe.exercise(self.sdk, self.spec, Path("."))

    def test_import_shadow_rejected_before_execution(self):
        with patch.object(probe.importlib.machinery.PathFinder, "find_spec",
                          return_value=types.SimpleNamespace(origin="/shadow/gg_core/__init__.py")), \
                patch.object(probe.importlib, "import_module") as load:
            with self.assertRaisesRegex(AcceptanceError, "package-import-shadow"):
                probe.import_installed(Path("/installed"), "gg_core/_core.pyd", "1.0.0")
            load.assert_not_called()


class ReceiptTests(unittest.TestCase):
    def test_exact_spec_pin_approved_profile_and_embedded_ids(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            path = root / "spec.json"
            spec = {"source_commit": "c"*40, "binary_sha256": "d"*64,
                    "embedding": {"id": "embed", "model": "models/embed.onnx"},
                    "classification": {"id": "classify", "model": "models/classify.onnx"}}
            for task in probe.TASKS:
                for key in ("model_sha256", "tokenizer_sha256", "manifest_sha256"):
                    spec[task][key] = "a"*64
            path.write_text(json.dumps(spec))
            args = types.SimpleNamespace(spec=path, stage=root, spec_sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                                         wheel_source_commit="c"*40)
            with patch.object(probe, "verify_spec"), patch.object(
                    probe, "fixture_profile", return_value="historical-approved-baseline"):
                actual, pins = probe.verified_stage(args)
                self.assertEqual(actual, spec)
                self.assertEqual(pins["spec_sha256"], args.spec_sha256)
                args.wheel_source_commit = "e"*40
                with self.assertRaisesRegex(AcceptanceError, "source-claim-mismatch"):
                    probe.verified_stage(args)
                args.wheel_source_commit = "c"*40
                spec["embedding"]["id"] = "other"
                path.write_text(json.dumps(spec))
                with self.assertRaisesRegex(AcceptanceError, "spec-sha"):
                    probe.verified_stage(args)
                args.spec_sha256 = hashlib.sha256(path.read_bytes()).hexdigest()
                with self.assertRaisesRegex(AcceptanceError, "embedded-id-must-match"):
                    probe.verified_stage(args)
            with patch.object(probe, "verify_spec"), patch.object(probe, "fixture_profile", return_value="custom-staged"):
                with self.assertRaisesRegex(AcceptanceError, "approved-fixtures"):
                    probe.verified_stage(args)

    def test_post_pin_mismatch_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            stage = root / "stage"
            stage.mkdir()
            venv = root / "venv"
            site = venv / "site"
            site.mkdir(parents=True)
            receipt = root / "receipt.json"
            argv = ["--stage", str(stage), "--spec", str(root/"s"), "--wheel", str(root/"w"),
                    "--receipt", str(receipt), "--spec-sha256", "a"*64,
                    "--wheel-sha256", "b"*64, "--wheel-source-commit", "c"*40,
                    "--expected-version", "1.0.0"]
            with patch.object(probe.sys, "flags", types.SimpleNamespace(isolated=1, dont_write_bytecode=1)), \
                    patch.object(probe.sys, "prefix", str(venv)), \
                    patch.object(probe.sysconfig, "get_path", return_value=str(site)), \
                    patch.dict(probe.os.environ, {}, clear=True), \
                    patch.object(probe, "verified_stage", side_effect=[({}, {"pin": "before"}), ({}, {"pin":"after"})]), \
                    patch.object(probe, "verify_wheel", return_value=({"pin": "wheel"}, "gg_core/_core.pyd")), \
                    patch.object(probe, "import_installed"), \
                    patch.object(probe, "exercise", return_value={"synthetic": "PASS"}), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(probe.main(argv), 1)
            doc = json.loads(receipt.read_bytes())
            self.assertEqual(doc["status"], "FAIL")
            self.assertEqual(doc["error_code"], "python-consumer-post-run-custody")
            old = receipt.read_bytes()
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(probe.main(argv), 1)
            self.assertEqual(receipt.read_bytes(), old)

    def test_receipt_does_not_create_inside_stage(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            output = root / "receipt.json"
            argv = ["--stage", d, "--spec", "/none", "--wheel", "/none",
                    "--receipt", str(output), "--spec-sha256", "a"*64,
                    "--wheel-sha256", "b"*64, "--wheel-source-commit", "c"*40,
                    "--expected-version", "1.0.0"]
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(probe.main(argv), 1)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
