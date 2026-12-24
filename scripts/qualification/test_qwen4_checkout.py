"""Model-free r9 packaging provenance tests with real Git commits."""
import hashlib
from pathlib import Path
import subprocess
import tempfile
import unittest

import verify_qwen4_zip as gate


class CheckoutTests(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), "-c", "user.name=Fixture",
                                        "-c", "user.email=fixture@example.invalid", *args], text=True).strip()

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        self.lock = self.root / "core-runtime/Cargo.lock"
        self.lock.parent.mkdir()
        self.lock.write_bytes(b"lock")
        build = self.commit()
        base = self.root / "packaging/qwen4-dev"
        (base / "scripts").mkdir(parents=True)
        self.hashes = {}
        for name in gate.FILES:
            if name in gate.DOCUMENTS or name in (gate.MODEL, "README.md") or name.startswith("scripts/"):
                path = base / ("qwen4.manifest.json" if name == gate.MODEL else name)
                if name in gate.DOCUMENTS:
                    path = self.root / name
                path.write_bytes(name.encode())
                self.hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
        self.source = dict(build_commit=build, package_commit=self.commit(),
                           cargo_lock_sha256=hashlib.sha256(b"lock").hexdigest())

    def check(self):
        gate.check_checkout(self.root, self.source, self.hashes)

    def test_stale_legal_files(self):
        for name in ("LICENSE", "NOTICE"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "checkout differs: " + name):
                gate.check_checkout(self.root, self.source, {**self.hashes, name: "0" * 64})

    def test_distinct_build_and_package(self):
        self.check()
        self.source["package_commit"] = self.source["build_commit"]
        with self.assertRaisesRegex(ValueError, "revision"):
            self.check()

    def test_stale_operator_files(self):
        for name in self.hashes:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "checkout differs"):
                gate.check_checkout(self.root, self.source, {**self.hashes, name: "0" * 64})

    def test_dirty_and_runtime_drift(self):
        self.lock.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "dirty"):
            self.check()
        self.source["package_commit"] = self.commit()
        with self.assertRaisesRegex(ValueError, "runtime differs"):
            self.check()

    def test_lock_digest(self):
        self.source["cargo_lock_sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "lockfile differs"):
            self.check()

    def test_checkout_and_extraction_together(self):
        import shutil
        from test_verify_qwen4_zip import PACKAGE, ZipTests

        for name in self.hashes:
            if name in gate.DOCUMENTS:
                shutil.copyfile(PACKAGE.parents[1] / name, self.root / name)
                continue
            relative = "qwen4.manifest.json" if name == gate.MODEL else name
            shutil.copyfile(PACKAGE / relative, self.root / "packaging/qwen4-dev" / relative)
        self.source["package_commit"] = self.commit()
        archive = ZipTests()
        archive.check("packaged-scripts", self.root, self.source)
        # The archive and extraction agree, but a stale chat script differs from HEAD.
        with self.assertRaisesRegex(ValueError, "checkout differs: scripts/GgCoreChat.ps1"):
            archive.check("packaged-scripts", self.root, self.source, stale=True)
