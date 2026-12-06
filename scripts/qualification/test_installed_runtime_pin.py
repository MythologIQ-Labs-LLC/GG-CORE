import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from installed_runtime_pin import REQUIRED, RuntimePinError, runtime_receipt, verify_runtime


class InstalledRuntimePin(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.binary = self.root / "gg-core-cli.exe"
        self.manifest = self.root / "gg-core-package.json"
        self.commit = "a" * 40
        files = []
        for name in sorted(REQUIRED | {"gg_core.dll"}):
            data = name.encode()
            (self.root / name).write_bytes(data)
            files.append({"path": name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)})
        self.doc = {"schema": "gg-core-offline-package/v1", "name": "GG-CORE",
                    "target": "windows-x86_64", "commit": self.commit, "files": files}
        self.pin = self.write_manifest()

    def write_manifest(self):
        raw = json.dumps(self.doc).encode()
        self.manifest.write_bytes(raw)
        return hashlib.sha256(raw).hexdigest()

    def check(self, pin=None):
        return verify_runtime(self.binary, self.manifest, pin or self.pin, self.commit)

    def test_exact_inventory(self):
        self.assertEqual(len(self.check()["runtime_files"]), 6)

    def test_changed_dll_same_size(self):
        path = self.root / "msvcp140.dll"
        path.write_bytes(b"x" * path.stat().st_size)
        with self.assertRaises(RuntimePinError):
            self.check()

    def test_missing_dll(self):
        (self.root / "vcomp140.dll").unlink()
        with self.assertRaises(RuntimePinError):
            self.check()

    def test_extra_dll(self):
        (self.root / "extra.dll").write_bytes(b"extra")
        with self.assertRaises(RuntimePinError):
            self.check()

    def test_manifest_substitution(self):
        self.doc["version"] = "other"
        self.write_manifest()
        with self.assertRaises(RuntimePinError):
            self.check()

    def test_wrong_producer_even_with_valid_pin(self):
        self.doc["commit"] = "b" * 40
        with self.assertRaises(RuntimePinError):
            self.check(self.write_manifest())

    def test_duplicate_casefold_manifest_entry(self):
        duplicate = dict(self.doc["files"][0])
        duplicate["path"] = duplicate["path"].upper()
        self.doc["files"].append(duplicate)
        with self.assertRaises(RuntimePinError):
            self.check(self.write_manifest())

    def test_nested_dll_refused(self):
        self.doc["files"].append({"path": "nested/x.dll", "sha256": "b" * 64, "size": 1})
        with self.assertRaises(RuntimePinError):
            self.check(self.write_manifest())

    def test_boolean_size_refused(self):
        self.doc["files"][0]["size"] = True
        with self.assertRaises(RuntimePinError):
            self.check(self.write_manifest())

    def test_symlink_refused(self):
        path = self.root / "vcomp140.dll"
        data = path.read_bytes()
        path.unlink()
        other = self.root / "other.txt"
        other.write_bytes(data)
        try:
            path.symlink_to(other)
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaises(RuntimePinError):
            self.check()

    def test_partial_pin_refused(self):
        args = argparse.Namespace(installed_manifest=self.manifest, installed_manifest_sha256=None)
        with self.assertRaises(RuntimePinError):
            runtime_receipt(args, self.binary, self.commit)

    def test_unpinned_is_diagnostic(self):
        args = argparse.Namespace(installed_manifest=None, installed_manifest_sha256=None)
        self.assertEqual(runtime_receipt(args, self.binary, self.commit),
                         {"custody": "unqualified-diagnostic"})


if __name__ == "__main__":
    unittest.main()
