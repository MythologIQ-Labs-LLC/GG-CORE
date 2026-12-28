"""Windows PowerShell native SHA-256 fixture; no model or package install."""
import hashlib
import tempfile
import unittest
from pathlib import Path

import packaging_test_support as s


@unittest.skipUnless(s.IS_WINDOWS and s.POWERSHELL, "native Windows PowerShell required")
class FrameworkHashTests(unittest.TestCase):
    def test_known_answers_literal_relative_and_release_handle(self):
        vectors = [b"", b"abc", bytes(range(256)) * 1025]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "path with spaces"
            root.mkdir()
            for index, payload in enumerate(vectors):
                path = root / f"fixture[{index}].bin"
                path.write_bytes(payload)
                for args in ((path,), (path.name, "-BaseDirectory", root)):
                    with self.subTest(index=index, args=args):
                        result = s.run_ps("test-packaging-sha256.ps1", "-Path", *args,
                                          "-VerifyExclusiveAfter")
                        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                        self.assertEqual(result.stdout.splitlines(), [hashlib.sha256(payload).hexdigest()])
                path.unlink()

    def test_same_size_tamper_changes_digest(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "tamper.bin"
            for data in (b"payload", b"payloae"):
                path.write_bytes(data)
                result = s.run_ps("test-packaging-sha256.ps1", "-Path", path)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(result.stdout.splitlines(), [hashlib.sha256(data).hexdigest()])

    def test_missing_directory_and_locked_file_fail_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "locked.bin"
            path.write_bytes(b"exclusive")
            for args in ((root / "missing.bin",), (root,), (path, "-ExclusiveDuring")):
                with self.subTest(args=args):
                    result = s.run_ps("test-packaging-sha256.ps1", "-Path", *args)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertFalse(result.stdout.strip())
            path.unlink()
