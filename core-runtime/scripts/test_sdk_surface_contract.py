"""Model-free C/Python SDK surface consistency guard (#112).

Static source checks only: no compiler, wheel, native library or model.
They catch three kinds of drift that a Rust-only build does not report:

* the committed ``include/gg_core.h`` against the ``src/ffi`` exports;
* the frozen C export names and ``CoreErrorCode`` values;
* the ``gg_core`` Python stub and package exports against the PyO3 source.

A pass is source consistency, not ABI, layout, link or runtime evidence.
"""
import ast
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
FFI = ROOT / "src" / "ffi"
PY_SRC = ROOT / "src" / "python"
HEADER = ROOT / "include" / "gg_core.h"
STUB = ROOT / "python" / "gg_core" / "_core.pyi"
PACKAGE = ROOT / "python" / "gg_core" / "__init__.py"

# Removing or renaming an entry breaks every linked C consumer. Additions are
# deliberate: extend this list in the same change that adds the export.
FROZEN_EXPORTS = frozenset(
    """core_authenticate core_classify core_clear_last_error core_config_default
    core_embed core_embed_batch core_free_classification_result
    core_free_embedding_result core_free_model_metadata core_free_result
    core_free_string core_get_last_error core_get_metrics_json
    core_health_check core_infer core_infer_bounded core_infer_streaming
    core_infer_with_timeout core_infer_with_usage core_is_alive core_is_ready
    core_model_count core_model_info core_model_list core_model_load
    core_model_unload core_runtime_create core_runtime_destroy core_session_id
    core_session_release core_session_validate""".split()
)

# Numeric values are ABI: a consumer compiled against an older header keeps
# comparing against these integers.
FROZEN_ERROR_CODES = {
    "Ok": 0, "NullPointer": -1, "InvalidConfig": -2, "AuthFailed": -3,
    "SessionExpired": -4, "SessionNotFound": -5, "RateLimited": -6,
    "ModelNotFound": -7, "ModelLoadFailed": -8, "InferenceFailed": -9,
    "ContextExceeded": -10, "InvalidParams": -11, "QueueFull": -12,
    "ShuttingDown": -13, "Timeout": -14, "Cancelled": -15,
    "BufferTooSmall": -16, "SecurityRejected": -17, "Internal": -99,
}

EXPORT_RE = re.compile(
    r'#\[no_mangle\]\s*pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+(\w+)'
)
FIELD_RE = re.compile(r"#\[pyo3\(get[^\]]*\]\s*pub\s+(\w+)\s*:")


def read(path):
    return path.read_text(encoding="utf-8")


def source_exports():
    names = []
    for path in sorted(FFI.glob("*.rs")):
        names.extend(EXPORT_RE.findall(read(path)))
    return names


def header_exports():
    return re.findall(r"\b(core_\w+)\s*\(", read(HEADER))


def enum_values(text, pattern):
    return {name: int(value) for name, value in re.findall(pattern, text)}


def source_error_codes():
    body = re.search(r"pub enum CoreErrorCode \{(.*?)\n\}", read(FFI / "error.rs"), re.S)
    return enum_values(body.group(1), r"(\w+)\s*=\s*(-?\d+),")


def header_error_codes():
    return enum_values(read(HEADER), r"CoreErrorCode_(\w+)\s*=\s*(-?\d+),")


def pyclass_fields():
    """Map each PyO3 class to its `#[pyo3(get)]` attribute names."""
    fields = {}
    for path in sorted(PY_SRC.glob("*.rs")):
        for name, body in re.findall(r"pub struct (\w+) \{(.*?)\n\}", read(path), re.S):
            found = FIELD_RE.findall(body)
            if found:
                fields[name] = set(found)
    return fields


def stub_classes():
    """Map each stub class to its annotated (non-property) attributes."""
    tree = ast.parse(read(STUB))
    classes = {}
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            classes[node.name] = {
                item.target.id for item in node.body if isinstance(item, ast.AnnAssign)
            }
    return classes


def package_all():
    tree = ast.parse(read(PACKAGE))
    for node in tree.body:
        if isinstance(node, ast.Assign) and node.targets[0].id == "__all__":
            return set(ast.literal_eval(node.value))
    raise AssertionError("gg_core/__init__.py defines no __all__")


def module_registrations():
    text = read(PY_SRC / "mod.rs")
    classes = re.findall(r"add_class::<\w+::(\w+)>", text)
    named = re.findall(r'\.add\(\s*"(\w+)"', text)
    return set(classes) | set(named)


class CHeaderContract(unittest.TestCase):
    def test_header_declares_exactly_the_source_exports(self):
        source, header = source_exports(), header_exports()
        self.assertEqual(len(source), len(set(source)), "duplicate FFI export")
        self.assertEqual(len(header), len(set(header)), "duplicate declaration")
        self.assertEqual(set(source), set(header))

    def test_export_names_are_frozen(self):
        exports = set(source_exports())
        self.assertEqual(FROZEN_EXPORTS - exports, set(), "export removed")
        self.assertEqual(exports - FROZEN_EXPORTS, set(), "unrecorded export")

    def test_error_codes_match_header_and_frozen_values(self):
        source = source_error_codes()
        self.assertEqual(source, header_error_codes())
        self.assertEqual(source, FROZEN_ERROR_CODES)
        self.assertEqual(len(set(source.values())), len(source))

    def test_header_is_plain_c_with_cpp_guards(self):
        text = read(HEADER)
        self.assertIn("#ifndef GG_CORE_H", text)
        self.assertIn('extern "C" {', text)
        self.assertNotIn("enum class", text)


class PythonStubContract(unittest.TestCase):
    def test_stub_attributes_match_pyo3_fields(self):
        stub = stub_classes()
        for name, fields in pyclass_fields().items():
            with self.subTest(pyclass=name):
                self.assertIn(name, stub)
                self.assertEqual(stub[name], fields)

    def test_package_exports_are_registered_and_stubbed(self):
        exported = package_all()
        registered = module_registrations()
        stub_names = set(stub_classes()) | {"__version__"}
        self.assertEqual(exported - registered, set(), "exported, not registered")
        self.assertEqual(exported - stub_names, set(), "exported, not stubbed")

    def test_stub_has_no_unregistered_class(self):
        self.assertEqual(set(stub_classes()) - module_registrations(), set())


if __name__ == "__main__":
    unittest.main()
