"""Model-free fail-closed controls for the reviewed source-only identity delta."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest

import sdk112_c_identity_gate as gate
import sdk112_header_inventory as inventory


class HeaderControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.old = Path(os.environ.get("SDK112_HISTORICAL_HEADER", str(inventory.HISTORICAL_HEADER))).read_bytes()
        cls.fixture = gate.expected_fixture(cls.old)

    def test_exact_delta_fixture(self):
        result = gate.check_header(self.fixture)
        self.assertEqual(result["declarations"], 32)
        self.assertEqual(result["removed_macro_count"], 34)
        self.assertFalse(result["generation_proven"])
        self.assertFalse(result["abi_qualified"])

    def reject(self, raw):
        with self.assertRaises(ValueError):
            gate.check_header(raw)

    def test_retained_native_header_exact_bytes_and_shape(self):
        raw = inventory.HEADER.read_bytes()
        self.assertEqual(hashlib.sha256(raw).hexdigest(),
                         "401c12e7fab4d8fd10be2ee1265d277aae0a2bf87bcfcdc71daf6dbec5769707")
        self.assertEqual(gate.check_header(raw)["declarations"], 32)
        self.assertEqual(hashlib.sha256(inventory.HISTORICAL_HEADER.read_bytes()).hexdigest(),
                         gate.BASELINE_HASH)

    def test_stale_header_refused(self):
        self.reject(self.old)

    def test_wrong_identity_signature(self):
        self.reject(self.fixture.replace(gate.DECL.encode(), b"CoreErrorCode core_get_build_identity_json(char *out_json);"))

    def test_existing_signature_drift(self):
        self.reject(self.fixture.replace(b"void core_clear_last_error(void);", b"void core_clear_last_error(int param);"))

    def test_enum_drift(self):
        self.reject(self.fixture.replace(b"CoreErrorCode_NullPointer = -1", b"CoreErrorCode_NullPointer = -98"))

    def test_layout_drift(self):
        self.reject(self.fixture.replace(b"uint64_t timeout_ms;", b"uint32_t timeout_ms;"))

    def test_retained_limit_drift(self):
        self.reject(self.fixture.replace(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 31"))

    def test_removed_macro_reappears(self):
        self.reject(self.fixture.replace(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 32\n#define MAX_SCHEMA_BYTES 16384"))

    def test_extra_macro(self):
        self.reject(self.fixture.replace(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 32\n#define UNREVIEWED 1"))

    def test_duplicate_declaration(self):
        self.reject(self.fixture.replace(gate.DECL.encode(), (gate.DECL + "\n" + gate.DECL).encode()))

    def test_unreviewed_declaration(self):
        self.reject(self.fixture.replace(gate.DECL.encode(), (gate.DECL + "\nvoid core_unreviewed(void);").encode()))


class SourceControls(unittest.TestCase):
    def test_exact_source_config(self):
        self.assertEqual(gate.check_source()["status"], "SOURCE_CONTROLS_PASS")

    def reject_source_mutation(self, path, before, after):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = [
                "core-runtime/cbindgen.toml", "core-runtime/src/build_identity.rs",
                "core-runtime/src/version_info.rs", "core-runtime/src/ffi/build_identity.rs",
                "core-runtime/src/ffi/mod.rs", *(x[0] for x in gate.ASSOCIATED.values())
            ]
            for name in paths:
                dest = root / name
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(gate.ROOT / name, dest)
            p = root / path
            source = p.read_text()
            self.assertIn(before, source)
            p.write_text(source.replace(before, after, 1))
            with self.assertRaises(ValueError):
                gate.check_source(root)

    def test_missing_top_level_exclusion(self):
        self.reject_source_mutation("core-runtime/cbindgen.toml", '  "MAX_SCHEMA_BYTES",', "")

    def test_missing_associated_exclusion(self):
        self.reject_source_mutation("core-runtime/src/security/encryption_core.rs", "    /// cbindgen:ignore\n", "")

    def test_unreviewed_export_exclusion(self):
        self.reject_source_mutation("core-runtime/cbindgen.toml", '  "MAX_SCHEMA_BYTES",', '  "MAX_SCHEMA_BYTES", "MAX_BATCH_SIZE",')

    def test_missing_shared_producer(self):
        self.reject_source_mutation("core-runtime/src/ffi/build_identity.rs", "crate::build_identity::version_json", "other_producer")

    def test_missing_null_initialization(self):
        self.reject_source_mutation("core-runtime/src/ffi/build_identity.rs", "out_json.write(ptr::null_mut())", "other_write()")


class IdentityDocumentControls(unittest.TestCase):
    def setUp(self):
        self.pins = ("a" * 40, "0.9.0", "windows-x86_64", ["ffi"])
        self.doc = dict(zip(gate.KEYS, ["GG-CORE", self.pins[1], self.pins[0],
                                       "2026-12-28", "1.89.0", self.pins[3],
                                       "V1", self.pins[2], "not-compiled"]))

    def check(self):
        return gate.check_document(json.dumps(self.doc).encode(), *self.pins)

    def test_expected_document(self):
        self.assertEqual(self.check()["status"], "EXPECTED_PRODUCER_PINS_MATCH")

    def test_unknown_or_wrong_commit(self):
        for value in ("unknown", "b" * 40):
            self.doc["commit"] = value
            with self.assertRaises(ValueError):
                self.check()

    def test_wrong_version(self):
        self.doc["version"] = "1.0.0"
        with self.assertRaises(ValueError):
            self.check()

    def test_wrong_feature_set(self):
        self.doc["features"] = ["ffi", "cuda"]
        with self.assertRaises(ValueError):
            self.check()

    def test_duplicate_keys(self):
        raw = json.dumps(self.doc).encode().replace(b'{"name":', b'{"name":"wrong","name":', 1)
        with self.assertRaises(ValueError):
            gate.check_document(raw, *self.pins)


if __name__ == "__main__":
    unittest.main()
