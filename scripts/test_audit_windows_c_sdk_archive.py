"""Pure Python negative and positive controls; no native SDK binaries."""
import io
import struct
import tarfile
import tempfile
import unittest
from pathlib import Path

import audit_windows_c_sdk_archive as sdk

HEADER = b"/* core_not_a_declaration() */\nvoid core_a(void);\nint core_b(int x);\n"


def member(data, name=b"gg_core.dll/"):
    header = name.ljust(16) + b"0".ljust(12) + b"0".ljust(6) + b"0".ljust(6)
    header += b"100644".ljust(8) + str(len(data)).encode().ljust(10) + b"`\n"
    return header + data + (b"\n" if len(data) % 2 else b"")


def import_record(symbol, machine=sdk.AMD64, dll=b"gg_core.dll", flags=4):
    body = symbol.encode("ascii") + b"\0" + dll + b"\0"
    return member(struct.pack("<HHHHIIHH", 0, 0xffff, 0, machine, 0, len(body), 0, flags) + body)


def import_library(*symbols):
    return sdk.AR_MAGIC + member(b"fixture linker table", b"/") + b"".join(map(import_record, symbols))


class WindowsSdkArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.stage = self.root / "gg-core-test-windows-x86_64"
        self.stage.mkdir()
        (self.stage / "gg_core.dll").write_bytes(b"opaque DLL fixture")
        (self.stage / "gg_core.h").write_bytes(HEADER)
        (self.stage / "gg_core.dll.lib").write_bytes(import_library("core_a", "core_b"))
        self.archive = self.root / "package.tar.gz"

    def pack(self, omit=None, override=None, additions=()):
        with tarfile.open(self.archive, "w:gz") as archive:
            for file in self.stage.iterdir():
                if file.name == omit:
                    continue
                name = f"{self.stage.name}/{file.name}"
                data = override[file.name] if override and file.name in override else file.read_bytes()
                info = tarfile.TarInfo(name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
            for name, data, type_ in additions:
                info = tarfile.TarInfo(name)
                info.type = type_
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))

    def assert_library_refused(self, data, message):
        (self.stage / "gg_core.dll.lib").write_bytes(data)
        self.pack()
        with self.assertRaisesRegex(ValueError, message):
            sdk.audit(self.archive, self.stage)

    def test_exact_generated_header_symbol_set(self):
        header = Path(__file__).resolve().parents[1] / "core-runtime/include/gg_core.h"
        symbols = sdk.header_symbols(header.read_bytes())
        # No hardcoded import count in the validator; use the actual source.
        self.assertIn("core_runtime_create", symbols)
        self.assertIn("core_infer_with_usage", symbols)
        self.assertGreater(len(symbols), 1)
        (self.stage / "gg_core.h").write_bytes(header.read_bytes())
        (self.stage / "gg_core.dll.lib").write_bytes(import_library(*sorted(symbols)))
        self.pack()
        self.assertEqual(sdk.audit(self.archive, self.stage), len(symbols))

    def test_positive(self):
        self.pack()
        self.assertEqual(sdk.audit(self.archive, self.stage), 2)

    def test_missing_archive_member(self):
        for name in sdk.SDK_FILES:
            with self.subTest(name=name):
                self.pack(omit=name)
                with self.assertRaisesRegex(ValueError, "missing SDK"):
                    sdk.audit(self.archive, self.stage)

    def test_tampered_bytes_equal_length(self):
        self.pack(override={"gg_core.dll": b"x" * len((self.stage / "gg_core.dll").read_bytes())})
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            sdk.audit(self.archive, self.stage)

    def test_duplicate_or_case_alias(self):
        for name in ("gg_core.dll.lib", "GG_CORE.DLL.LIB", "../gg_core.dll.lib", "gg_core.dll.lib."):
            with self.subTest(name=name):
                self.pack(additions=[(f"{self.stage.name}/{name}", b"x", tarfile.REGTYPE)])
                with self.assertRaisesRegex(ValueError, "unexpected/duplicate"):
                    sdk.audit(self.archive, self.stage)

    def test_archive_link(self):
        self.pack(omit="gg_core.dll", additions=[
            (f"{self.stage.name}/gg_core.dll", b"", tarfile.SYMTYPE)
        ])
        with self.assertRaisesRegex(ValueError, "invalid SDK archive member"):
            sdk.audit(self.archive, self.stage)

    def test_missing_and_empty_staged_sdk(self):
        path = self.stage / "gg_core.dll.lib"
        path.unlink()
        self.pack(omit=path.name)
        with self.assertRaises(FileNotFoundError):
            sdk.audit(self.archive, self.stage)
        path.touch()
        with self.assertRaisesRegex(ValueError, "nonempty"):
            sdk.audit(self.archive, self.stage)

    def test_stale_or_extra_core_import(self):
        self.assert_library_refused(import_library("core_a"), "missing=.*core_b")
        self.assert_library_refused(import_library("core_a", "core_b", "core_extra"), "unexpected=.*core_extra")

    def test_wrong_machine_and_dll(self):
        self.assert_library_refused(sdk.AR_MAGIC + import_record("core_a", machine=0x14c),
                                    "not a valid x64")
        self.assert_library_refused(sdk.AR_MAGIC + import_record("core_a", dll=b"wrong.dll"),
                                    "wrong DLL")

    def test_non_code_or_ordinal_import(self):
        for flags in (0, 5):
            with self.subTest(flags=flags):
                self.assert_library_refused(sdk.AR_MAGIC + import_record("core_a", flags=flags),
                                            "invalid named x64 code import")

    def test_malformed_framing(self):
        self.assert_library_refused(b"not an import library", "not a COFF archive")
        self.assert_library_refused(import_library("core_a", "core_b")[:-4], "truncated COFF")
        self.assert_library_refused(sdk.AR_MAGIC + member(sdk.IMPORT_MAGIC), "truncated short import")

    def test_duplicate_short_import(self):
        self.assert_library_refused(import_library("core_a", "core_a", "core_b"), "duplicate short import")

    def test_header_no_declarations(self):
        (self.stage / "gg_core.h").write_bytes(b"// core_a(void);\n")
        self.pack()
        with self.assertRaisesRegex(ValueError, "no unique"):
            sdk.audit(self.archive, self.stage)


if __name__ == "__main__":
    unittest.main()
