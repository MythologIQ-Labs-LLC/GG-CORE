"""Model-free source snapshot controls. No DLL, compiler or runner required."""
import copy
import json
import os
from pathlib import Path
import unittest

import sdk112_header_inventory as h


class HeaderInventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = Path(os.environ.get("SDK112_HISTORICAL_HEADER", str(h.HISTORICAL_HEADER))).read_bytes()
        cls.baseline = json.loads(h.BASELINE.read_text(encoding="utf-8"))

    def changed(self, old, new):
        self.assertEqual(self.raw.count(old), 1)
        result = h.inspect(self.raw.replace(old, new), self.baseline)
        self.assertEqual(result["status"], "REVIEW_REQUIRED")
        self.assertFalse(result["abi_qualified"])
        self.assertFalse(result["raw_exact_match"])
        return result

    def test_exact_snapshot(self):
        report = h.inspect(self.raw, self.baseline)
        self.assertEqual(report["status"], "SOURCE_SNAPSHOT_CONSISTENT")
        self.assertEqual((report["function_count"], report["object_macro_count"]), (31, 37))
        self.assertTrue(report["raw_exact_match"])
        self.assertFalse(report["abi_qualified"])

    def test_comment_change_is_not_abi_claim(self):
        result = h.inspect(self.raw.replace(b"// Get the last error", b"// Return the last error"), self.baseline)
        self.assertEqual(result["status"], "SOURCE_SNAPSHOT_CONSISTENT")
        self.assertFalse(result["raw_exact_match"])
        self.assertFalse(result["abi_qualified"])

    def test_macro_removed(self):
        result = self.changed(b"#define MAX_BATCH_SIZE 32", b"")
        self.assertEqual(result["changes"]["object_macros"]["removed"], ["MAX_BATCH_SIZE"])

    def test_macro_value_changed(self):
        result = self.changed(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 64")
        self.assertEqual(result["changes"]["object_macros"]["changed"], ["MAX_BATCH_SIZE"])

    def test_macro_added(self):
        result = self.changed(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 32\n#define FOREIGN_NAME 1")
        self.assertEqual(result["changes"]["object_macros"]["added"], ["FOREIGN_NAME"])

    def test_function_removed(self):
        result = self.changed(b"void core_clear_last_error(void);", b"")
        self.assertEqual(result["changes"]["declarations"]["removed"], ["core_clear_last_error"])

    def test_function_added(self):
        result = self.changed(b"void core_clear_last_error(void);", b"void core_clear_last_error(void);\nvoid core_unreviewed_api(void);")
        self.assertEqual(result["changes"]["declarations"]["added"], ["core_unreviewed_api"])

    def test_signature_changed(self):
        result = self.changed(b"void core_clear_last_error(void);", b"bool core_clear_last_error(void);")
        self.assertEqual(result["changes"]["declarations"]["changed"], ["core_clear_last_error"])

    def test_struct_layout_drift(self):
        result = self.changed(b"uint64_t shutdown_timeout_secs;", b"uint32_t shutdown_timeout_secs;")
        self.assertTrue(result["nonmacro_source_drift"])
        self.assertEqual(result["changes"]["declarations"]["changed"], [])
        self.assertEqual(result["changes"]["object_macros"]["changed"], [])

    def test_enum_value_drift(self):
        result = self.changed(b"CoreErrorCode_Internal = -99,", b"CoreErrorCode_Internal = -98,")
        self.assertTrue(result["nonmacro_source_drift"])

    def test_duplicate_macro_refused(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            h.snapshot(self.raw.replace(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE 32\n#define MAX_BATCH_SIZE 64"))

    def test_duplicate_function_refused(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            h.snapshot(self.raw.replace(b"void core_clear_last_error(void);", b"void core_clear_last_error(void);\nvoid core_clear_last_error(void);"))

    def test_unreviewed_function_like_macro_refused(self):
        with self.assertRaisesRegex(ValueError, "function-like"):
            h.snapshot(self.raw.replace(b"#define MAX_BATCH_SIZE 32", b"#define MAX_BATCH_SIZE(x) (x)"))

    def test_guard_refused(self):
        with self.assertRaisesRegex(ValueError, "guard"):
            h.snapshot(self.raw.replace(b"#define GG_CORE_H", b"#define GG_CORE_WRONG"))

    def test_baseline_not_silently_regenerated(self):
        altered = copy.deepcopy(self.baseline)
        altered["snapshot"]["object_macros"].pop("MAX_BATCH_SIZE")
        with self.assertRaisesRegex(ValueError, "31/37"):
            h.inspect(self.raw, altered)


if __name__ == "__main__":
    unittest.main()
