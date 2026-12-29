"""Model-free tests against the reviewed source and single-file drift controls."""
import contextlib
import io
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import public_api_reference as ref

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / "scripts/qualification/public_api_reference.py"


class PublicApiReferenceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name in (*ref.PATHS, ref.REFERENCE):
            destination = self.root / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, destination)

    def change(self, name, old, new):
        path = self.root / name
        data = path.read_text(encoding="utf-8")
        self.assertIn(old, data)
        path.write_text(data.replace(old, new, 1), encoding="utf-8")

    def run_cli(self, arg):
        out, err = io.StringIO(), io.StringIO()
        with patch("sys.argv", [str(CLI), arg, "--root", str(self.root)]), \
             contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            result = ref.main()
        return result, out.getvalue(), err.getvalue()

    def assert_drift(self, name):
        result, out, err = self.run_cli("--check")
        self.assertEqual(result, 1, err)
        self.assertNotIn("SOURCE_REFERENCE_MATCH", out)
        self.assertIn(name, err)
        self.assertEqual((self.root / ref.REFERENCE).read_bytes(),
                         (ROOT / ref.REFERENCE).read_bytes())

    def test_exact_source_matches_and_is_not_acceptance(self):
        result, out, err = self.run_cli("--check")
        self.assertEqual((result, err), (0, ""))
        self.assertIn("not installed conformance or release approval", out)
        doc = (self.root / ref.REFERENCE).read_text()
        for value in ("32 function declarations", "14 exported names", "40 explicit frame tags",
                      "3 value macros", "34 internal macros", "returns awaitables",
                      "not an approved supported API", "historical consumer was rebuilt",
                      "p95_latency_ms: Option<f64>", ref.SOURCE, ref.QUALIFIED_C_SOURCE):
            self.assertIn(value, doc)

    def test_render_is_stdout_only_and_matches_reference(self):
        result, out, err = self.run_cli("--render")
        self.assertEqual((result, err), (0, ""))
        self.assertEqual(out, (self.root / ref.REFERENCE).read_text())

    def test_c_prototype_drift(self):
        p = "core-runtime/include/gg_core.h"
        self.change(p, "core_is_ready(struct CoreRuntime *runtime)", "core_is_ready(void)")
        self.assert_drift(p)

    def test_c_typed_limit_drift_is_invalid(self):
        p = "core-runtime/include/gg_core.h"
        self.change(p, "#define MAX_BATCH_SIZE 32", "#define MAX_BATCH_SIZE 33")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("typed C limit and namespace contract drift", err)

    def test_additive_identity_declaration_removed_is_invalid(self):
        self.change("core-runtime/include/gg_core.h", ref.IDENTITY_DECL, "")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("31+1 C identity contract drift", err)

    def test_c_namespace_collision_reintroduced_is_invalid(self):
        self.change("core-runtime/include/gg_core.h", "#define MAX_BATCH_SIZE 32",
                    "#define MAX_BATCH_SIZE 32\n# define\tINTERNAL_LIMIT\t100")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("typed C limit and namespace contract drift", err)

    def test_c_function_like_macro_is_invalid(self):
        self.change("core-runtime/include/gg_core.h", "#define MAX_BATCH_SIZE 32",
                    "#define MAX_BATCH_SIZE 32\n#define INTERNAL_LIMIT(x) x")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("function-like C macro", err)

    def test_c_identity_registration_removed_is_invalid(self):
        self.change("core-runtime/src/ffi/mod.rs", "pub use build_identity::core_get_build_identity_json;", "")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("C producer identity registration drift", err)

    def test_python_async_context_reverted_is_invalid(self):
        self.change("core-runtime/python/gg_core/_core.pyi", "def __aenter__(self) -> Awaitable[AsyncSession]:",
                    "def __aenter__(self) -> AsyncSession:")
        result, _, err = self.run_cli("--check")
        self.assertEqual(result, 2)
        self.assertIn("async context-manager stub contract drift", err)

    def test_declared_version_change_is_visible_and_drift(self):
        p = "core-runtime/Cargo.toml"
        self.change(p, 'version = "1.0.0-rc.1"', 'version = "1.0.0-rc.2"')
        self.assertIn("1.0.0-rc.2", self.run_cli("--render")[1])
        self.assert_drift(p)

    def test_python_stub_signature_drift(self):
        p = "core-runtime/python/gg_core/_core.pyi"
        self.change(p, "def is_healthy(self) -> bool:", "def is_healthy(self) -> int:")
        self.assert_drift(p)

    def test_python_unregistered_export_is_invalid(self):
        p = "core-runtime/src/python/mod.rs"
        self.change(p, "m.add_class::<streaming::StreamingResult>()?;", "")
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_python_stub_missing_export_is_invalid(self):
        p = "core-runtime/python/gg_core/_core.pyi"
        self.change(p, "class StreamingResult:", "class NotStreamingResult:")
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_ipc_wire_rename_is_drift(self):
        p = "core-runtime/src/ipc/protocol_types.rs"
        self.change(p, 'rename = "handshake"', 'rename = "hello"')
        self.assert_drift(p)

    def test_ipc_duplicate_wire_tag_is_invalid(self):
        p = "core-runtime/src/ipc/protocol_types.rs"
        self.change(p, 'rename = "handshake_ack"', 'rename = "handshake"')
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_ipc_non_exhaustive_removed_is_invalid(self):
        p = "core-runtime/src/ipc/protocol_types.rs"
        self.change(p, "\n#[non_exhaustive]\npub enum IpcMessage", "\npub enum IpcMessage")
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_payload_change_without_tag_change(self):
        p = "core-runtime/src/ipc/protocol_structured.rs"
        original = (self.root / p).read_text()
        self.change(p, original, original + "\n// additional review-required edit\n")
        self.assert_drift(p)

    def test_status_quantile_becoming_nonnullable_is_invalid(self):
        p = "core-runtime/src/cli/status.rs"
        self.change(p, "pub p95_latency_ms: Option<f64>", "pub p95_latency_ms: f64")
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_rust_facade_drift(self):
        p = "core-runtime/src/runtime_facade.rs"
        self.change(p, "prompt: &str,", "prompt: &String,")
        self.assert_drift(p)

    def test_missing_reviewed_source_is_invalid(self):
        (self.root / "core-runtime/src/build_identity.rs").unlink()
        self.assertEqual(self.run_cli("--check")[0], 2)

    def test_edited_reference_does_not_pass(self):
        path = self.root / ref.REFERENCE
        path.write_text("approved release\n")
        result, out, err = self.run_cli("--check")
        self.assertEqual(result, 1)
        self.assertNotIn("SOURCE_REFERENCE_MATCH", out)
        self.assertIn("approved release", err)


if __name__ == "__main__":
    unittest.main()
