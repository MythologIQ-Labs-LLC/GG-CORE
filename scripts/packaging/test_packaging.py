"""Offline packaging, install, rollback and recovery tests.

Run: python scripts/packaging/test_packaging.py
Bash cases need Linux with bash and GNU tar; PowerShell cases (imported
from test_packaging_ps.py) need Windows PowerShell. Unavailable legs are
skipped, never faked. Everything runs in temporary directories with fake
binaries: no network, no root, no service is installed or started.
"""

import os
import shutil
import tarfile
import tempfile
import unittest
from pathlib import Path

import packaging_test_support as s
from test_packaging_ps import PowerShellPackagingTests  # noqa: F401  (collected)

BASH_OK = bool(s.BASH) and s.IS_LINUX and s.gnu_tar_available()


@unittest.skipUnless(BASH_OK, "needs Linux, bash and GNU tar")
class BashPackagingTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="gg-core-pkg-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.prefix, self.data, self.conf = self.tmp / "opt", self.tmp / "data", self.tmp / "etc"

    def build(self, version, label="dev", features=("gguf",), commit=s.COMMIT, out="out"):
        rel, vjson = s.make_release(self.tmp / "rel" / out, version, features, commit)
        res = s.run_bash("build-release-package.sh", "--release-dir", rel, "--out", self.tmp / out,
                         "--label", label, "--version-json", vjson, "--source-date-epoch", "1700000000")
        return res, s.package_dir(self.tmp / out, version)

    def built(self, version, out="out"):
        res, pkg = self.build(version, out=out)
        self.assertEqual(res.returncode, 0, res.stderr)
        return pkg

    def install(self, pkg, *extra):
        return s.run_bash("install-offline.sh", "--package", pkg, "--prefix", self.prefix,
                          "--data-dir", self.data, "--config-dir", self.conf, *extra)

    def rollback(self, *extra):
        return s.run_bash("rollback.sh", "--prefix", self.prefix, *extra)

    def pointer(self, name):
        link = self.prefix / "gg-core" / name
        return os.readlink(link) if link.is_symlink() else None

    def assert_refused(self, res, needle):
        self.assertNotEqual(res.returncode, 0, res.stdout)
        self.assertIn(needle, res.stderr)

    def test_manifest_schema_ordering_and_digests(self):
        doc = s.assert_manifest_contract(self, self.built("1.0.0"), "1.0.0")
        self.assertEqual(doc["authenticode"], "not-applicable")
        self.assertEqual(doc["features"], ["gguf"])
        self.assertIn("gg-core-cli", [f["path"] for f in doc["files"]])

    def test_build_is_deterministic(self):
        first, second = self.built("1.0.0", out="a"), self.built("1.0.0", out="b")
        archive = first.name + ".tar.gz"
        self.assertEqual(s.sha256(first.parent / archive), s.sha256(second.parent / archive))

    def test_release_requires_full_source_commit(self):
        for length in (7, 39, 41):
            with self.subTest(length=length):
                res, pkg = self.build("1.0.0", label="release", commit="a" * length,
                                      out=f"short-{length}")
                self.assert_refused(res, "commit")
                self.assertFalse(pkg.exists())

    def test_release_accepts_full_commit_and_dev_retains_short_id(self):
        for label, commit in [("release", s.COMMIT), ("dev", s.COMMIT[:7])]:
            res, pkg = self.build("1.0.0", label=label, commit=commit, out=label)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertTrue(pkg.is_dir())

    def test_release_label_refuses_missing_gguf_and_unknown_commit(self):
        res, pkg = self.build("1.0.0", label="release", features=("ffi",), out="nogguf")
        self.assert_refused(res, "gguf")
        self.assertFalse(pkg.exists())
        res, _ = self.build("1.0.0", label="release", commit="unknown", out="nocommit")
        self.assert_refused(res, "commit")

    def test_install_upgrade_rollback_keeps_state_untouched(self):
        self.assertEqual(self.install(self.built("1.0.0", out="a")).returncode, 0)
        res = self.install(self.built("1.1.0", out="b"))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual((self.pointer("current"), self.pointer("previous")), ("1.1.0", "1.0.0"))
        state = self.data / "state"
        self.assertEqual(state.stat().st_mode & 0o777, 0o700)
        (state / "switch-journal.log").write_text("sentinel\n")
        before = sorted((p.name, p.read_bytes()) for p in state.iterdir())
        res = self.rollback()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual((self.pointer("current"), self.pointer("previous")), ("1.0.0", "1.1.0"))
        self.assertEqual(sorted((p.name, p.read_bytes()) for p in state.iterdir()), before)

    def test_install_from_archive(self):
        pkg = self.built("1.0.0")
        res = self.install(pkg.parent / (pkg.name + ".tar.gz"))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(self.pointer("current"), "1.0.0")
        self.assertTrue((self.prefix / "gg-core" / "service" / "gg-core.service").is_file())

    def test_install_is_usable_by_the_service_user_under_a_private_umask(self):
        pkg = self.built("1.0.0")
        for path in [pkg, *pkg.rglob("*")]:  # as extracted under umask 077
            path.chmod(path.stat().st_mode & 0o700)
        previous = os.umask(0o077)
        try:
            res = self.install(pkg)
        finally:
            os.umask(previous)
        self.assertEqual(res.returncode, 0, res.stderr)
        root = self.prefix / "gg-core"
        for path in (self.prefix, root, root / "1.0.0", root / "1.0.0" / "gg-core-cli"):
            self.assertEqual(path.stat().st_mode & 0o777, 0o755, path)
        self.assertEqual((root / "1.0.0" / "LICENSE").stat().st_mode & 0o777, 0o644)
        self.assertEqual((self.data / "state").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.conf / "gg-core.env").stat().st_mode & 0o077, 0)

    def test_install_refuses_unsafe_member_ahead_of_a_long_listing(self):
        archive = self.tmp / "unsafe.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            for name in ["../escape", *(f"pkg/{i:05d}-{'x' * 40}" for i in range(4000))]:
                tar.addfile(tarfile.TarInfo(name))
        self.assert_install_refused(archive, "unsafe paths")

    def assert_install_refused(self, pkg, needle, *extra):
        self.assert_refused(self.install(pkg, *extra), needle)
        self.assertFalse((self.prefix / "gg-core" / "1.0.0").exists())
        self.assertIsNone(self.pointer("current"))

    def test_install_refuses_tampered_binary(self):
        pkg = self.built("1.0.0")
        with open(pkg / "gg-core-cli", "ab") as handle:
            handle.write(b"\n# tampered\n")
        self.assert_install_refused(pkg, "digest mismatch")

    def test_install_refuses_unlisted_file(self):
        pkg = self.built("1.0.0")
        (pkg / "extra.txt").write_text("not listed\n")
        self.assert_install_refused(pkg, "differ from SHA256SUMS")

    def test_install_refuses_manifest_disagreeing_with_sums(self):
        pkg = self.built("1.0.0")
        manifest = (pkg / s.MANIFEST).read_text(encoding="utf-8")
        digest = s.sha256(pkg / "LICENSE")
        (pkg / s.MANIFEST).write_text(manifest.replace(digest, "0" * 64), encoding="utf-8", newline="\n")
        s.rewrite_sums(pkg)
        self.assert_install_refused(pkg, "disagree")

    def test_install_refuses_wrong_manifest_pin_and_symlink(self):
        pkg = self.built("1.0.0")
        self.assert_install_refused(pkg, "pinned", "--manifest-sha256", "0" * 64)
        os.symlink("LICENSE", pkg / "LICENSE.link")
        self.assert_install_refused(pkg, "symlink")

    def test_rollback_refuses_missing_target(self):
        self.assertEqual(self.install(self.built("1.0.0")).returncode, 0)
        self.assert_refused(self.rollback(), "no rollback target")
        self.assert_refused(self.rollback("--to", "9.9.9"), "not installed")
        self.assert_refused(self.rollback("--to", "../etc"), "invalid target")
        self.assertEqual(self.pointer("current"), "1.0.0")

    def test_rollback_refuses_corrupt_target(self):
        self.assertEqual(self.install(self.built("1.0.0", out="a")).returncode, 0)
        self.assertEqual(self.install(self.built("1.1.0", out="b")).returncode, 0)
        old = self.prefix / "gg-core" / "1.0.0" / "LICENSE"
        old.chmod(0o644)
        old.write_text("corrupted\n")
        self.assert_refused(self.rollback(), "failed verification")
        self.assertEqual((self.pointer("current"), self.pointer("previous")), ("1.1.0", "1.0.0"))


@unittest.skipUnless(bool(s.BASH) and s.IS_LINUX, "needs Linux and bash")
class BashRecoverStateTests(unittest.TestCase):
    def setUp(self):
        self.data = Path(tempfile.mkdtemp(prefix="gg-core-recover-test-"))
        self.addCleanup(shutil.rmtree, self.data, ignore_errors=True)
        (self.data / "models").mkdir()
        (self.data / "tokenizers").mkdir()
        self.model = self.data / "models" / "m.gguf"
        self.model.write_bytes(b"GGUF fake model bytes")

    def recover(self, *extra):
        return s.run_bash("recover-state.sh", "--data-dir", self.data, "--prefix", self.data / "none", *extra)

    def write_manifest(self, digest, size):
        text = '{"model_id": "m", "sha256": "%s", "size_bytes": %d}\n' % (digest, size)
        (self.data / "models" / "m.gguf.manifest.json").write_text(text)

    def test_verify_models_accepts_matching_manifest(self):
        self.write_manifest(s.sha256(self.model), self.model.stat().st_size)
        res = self.recover("--verify-models")
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertIn("model: OK", res.stdout)

    def test_verify_models_refuses_mismatch_and_symlink(self):
        self.write_manifest("0" * 64, self.model.stat().st_size)
        res = self.recover("--verify-models")
        self.assertEqual(res.returncode, 1)
        self.assertIn("mismatch", res.stdout)
        self.write_manifest(s.sha256(self.model), self.model.stat().st_size)
        os.symlink(self.model, self.data / "models" / "alias.gguf")
        res = self.recover("--verify-models")
        self.assertEqual(res.returncode, 1)
        self.assertIn("symlink", res.stdout)

    def test_archive_requires_confirm(self):
        res = self.recover("--archive-journal")
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("--confirm", res.stderr)


if __name__ == "__main__":
    unittest.main()
