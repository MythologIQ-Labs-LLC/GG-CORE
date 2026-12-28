"""Windows PowerShell leg of the offline packaging tests.

Collected by test_packaging.py. Fake gg-core-cli.exe files are opaque bytes
that are never executed (-VersionJson, -NoExecCheck), installs go to a
temporary prefix/data directory, and no service is registered or started.
"""

import json
import shutil
import tarfile
import tempfile
import unittest
from pathlib import Path

import packaging_test_support as s

PS_OK = bool(s.POWERSHELL) and s.IS_WINDOWS


@unittest.skipUnless(PS_OK, "needs Windows PowerShell")
class PowerShellPackagingTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="gg-core-pkg-ps-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.prefix, self.data = self.tmp / "pf", self.tmp / "data"

    def build(self, version, label="dev", features=("gguf",), out="out", commit=s.COMMIT):
        rel, vjson = s.make_release(self.tmp / "rel" / out, version, features, commit)
        res = s.run_ps("build-release-package.ps1", "-ReleaseDir", rel, "-OutDir", self.tmp / out,
                       "-Label", label, "-VersionJson", vjson, "-SourceDateEpoch", "1700000000")
        return res, s.package_dir(self.tmp / out, version)

    def built(self, version, out="out"):
        res, pkg = self.build(version, out=out)
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        return pkg

    def install(self, pkg, *extra):
        return s.run_ps("install-offline.ps1", "-Package", pkg, "-Prefix", self.prefix,
                        "-DataDir", self.data, "-NoExecCheck", *extra)

    def rollback(self, *extra):
        return s.run_ps("rollback.ps1", "-Prefix", self.prefix, *extra)

    def pointer(self, name):
        path = self.prefix / "gg-core" / f"{name}.txt"
        return path.read_text(encoding="utf-8").strip() if path.exists() else None

    def assert_refused(self, res, needle):
        self.assertNotEqual(res.returncode, 0, res.stdout)
        self.assertIn(needle, res.stdout + res.stderr)

    def test_manifest_contract_matches_bash_layout(self):
        doc = s.assert_manifest_contract(self, self.built("1.0.0"), "1.0.0")
        self.assertEqual(doc["authenticode"], "not-checked")
        self.assertIn("gg-core-cli.exe", [f["path"] for f in doc["files"]])

    def build_ffi(self, out, omit=None, bad_import=False):
        # Inert fixtures; the builder receives -VersionJson and does not
        # invoke the CLI. No claim of native linker/ABI qualification.
        rel, vjson = s.make_release(self.tmp / "rel" / out, "1.0.0", ("gguf", "ffi"))
        payloads = {
            "gg_core.dll": b"opaque DLL fixture",
            "gg_core.h": b"void core_fixture(void);\n",
            "gg_core.dll.lib": (b"not COFF" if bad_import else
                                b"!<arch>\n" + b"/               " + b"0           "
                                + b"0     " + b"0     " + b"100644  " + b"4         " + b"`\n" + b"fake"),
        }
        for name, data in payloads.items():
            if name == omit:
                (rel / name).unlink(missing_ok=True)
            else:
                (rel / name).write_bytes(data)
        result = s.run_ps("build-release-package.ps1", "-ReleaseDir", rel, "-OutDir", self.tmp / out,
                          "-VersionJson", vjson, "-SourceDateEpoch", "1700000000")
        return result, s.package_dir(self.tmp / out, "1.0.0"), payloads

    def test_ffi_build_carries_exact_sdk_in_manifest_and_archive(self):
        result, pkg, payloads = self.build_ffi("sdk")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        manifest = s.assert_manifest_contract(self, pkg, "1.0.0")
        manifest_paths = {entry["path"] for entry in manifest["files"]}
        self.assertTrue(set(payloads) <= manifest_paths)
        archive = pkg.parent / (pkg.name + ".tar.gz")
        with tarfile.open(archive, "r:gz") as bundle:
            for name, data in payloads.items():
                member = f"{pkg.name}/{name}"
                self.assertEqual(bundle.getnames().count(member), 1)
                self.assertEqual(bundle.extractfile(member).read(), data)
                self.assertEqual((pkg / name).read_bytes(), data)

    def test_ffi_build_refuses_incomplete_or_non_coff_sdk(self):
        for name in ("gg_core.dll", "gg_core.h", "gg_core.dll.lib"):
            with self.subTest(name=name):
                result, pkg, _ = self.build_ffi("omit-" + name, omit=name)
                self.assert_refused(result, "C SDK package refused")
                self.assertFalse(pkg.exists())
        result, pkg, _ = self.build_ffi("bad-import", bad_import=True)
        self.assert_refused(result, "invalid COFF import archive")
        self.assertFalse(pkg.exists())

    def test_cli_only_build_does_not_ship_stale_import_library(self):
        rel, vjson = s.make_release(self.tmp / "rel" / "only-cli", "1.0.0", ("gguf",))
        (rel / "gg_core.dll.lib").write_bytes(b"stale")
        result = s.run_ps("build-release-package.ps1", "-ReleaseDir", rel, "-OutDir", self.tmp / "only-cli",
                          "-VersionJson", vjson, "-SourceDateEpoch", "1700000000")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        pkg = s.package_dir(self.tmp / "only-cli", "1.0.0")
        self.assertFalse((pkg / "gg_core.dll.lib").exists())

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

    def test_release_label_refusals(self):
        res, pkg = self.build("1.0.0", label="release", features=("ffi",), out="nogguf")
        self.assert_refused(res, "gguf")
        self.assertFalse(pkg.exists())
        res, pkg = self.build("1.0.0", label="release", out="noruntime")
        self.assert_refused(res, "missing")
        self.assertFalse(pkg.exists())

    def test_install_upgrade_and_rollback(self):
        self.assertEqual(self.install(self.built("1.0.0", out="a")).returncode, 0)
        res = self.install(self.built("1.1.0", out="b"))
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertEqual((self.pointer("current"), self.pointer("previous")), ("1.1.0", "1.0.0"))
        self.assertTrue((self.prefix / "gg-core" / "bin" / "gg-core-cli.cmd").is_file())
        sentinel = self.data / "state" / "switch-journal.log"
        sentinel.write_text("sentinel\n")
        res = self.rollback()
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertEqual((self.pointer("current"), self.pointer("previous")), ("1.0.0", "1.1.0"))
        self.assertEqual(sentinel.read_text(), "sentinel\n")

    def test_install_refuses_tampered_package_and_wrong_target(self):
        pkg = self.built("1.0.0")
        with open(pkg / "gg-core-cli.exe", "ab") as handle:
            handle.write(b"tampered")
        self.assert_refused(self.install(pkg), "digest mismatch")
        self.assertIsNone(self.pointer("current"))
        pkg = self.built("1.0.0", out="foreign")
        manifest = json.loads((pkg / s.MANIFEST).read_text(encoding="utf-8"))
        text = (pkg / s.MANIFEST).read_text(encoding="utf-8")
        (pkg / s.MANIFEST).write_text(text.replace(manifest["target"], "windows-sparc"), encoding="utf-8", newline="\n")
        s.rewrite_sums(pkg)
        self.assert_refused(self.install(pkg), "does not match this host")

    def test_rollback_refuses_missing_and_corrupt_target(self):
        self.assertEqual(self.install(self.built("1.0.0", out="a")).returncode, 0)
        self.assert_refused(self.rollback(), "no rollback target")
        self.assert_refused(self.rollback("-To", "9.9.9"), "not installed")
        self.assertEqual(self.install(self.built("1.1.0", out="b")).returncode, 0)
        (self.prefix / "gg-core" / "1.0.0" / "LICENSE").write_text("corrupted\n")
        self.assert_refused(self.rollback(), "failed verification")
        self.assertEqual(self.pointer("current"), "1.1.0")


if __name__ == "__main__":
    unittest.main()
