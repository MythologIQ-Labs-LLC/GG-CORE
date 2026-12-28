"""Source-level tripwire for #112 (does not qualify the compiled extension)."""
import ast
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SESSION = ROOT / "core-runtime/src/python/session.rs"
RUNTIME = ROOT / "core-runtime/src/python/runtime.rs"
STUB = ROOT / "core-runtime/python/gg_core/_core.pyi"


class AsyncContextSourceContract(unittest.TestCase):
    def test_native_context_hooks_return_awaitables(self):
        async_session = SESSION.read_text().split("#[pymethods]\nimpl AsyncSession {")[1]
        for hook in ("__aenter__", "__aexit__"):
            self.assertRegex(
                async_session,
                rf"fn {hook}<'py>\([\s\S]*?\) -> PyResult<Bound<'py, PyAny>>",
            )
        self.assertIn('.call_method0("get_running_loop")?', async_session)
        self.assertIn('.call_method0("create_future")', async_session)
        self.assertIn('future.call_method1("set_result", (slf,))?', async_session)
        self.assertIn('future.call_method1("set_result", (false,))?', async_session)
        exit_body = async_session.split("fn __aexit__")[1]
        self.assertLess(
            exit_body.index("self.valid = false;"),
            exit_body.index("context_future(py)?"),
        )
        entry_body = async_session.split("fn __aenter__")[1].split("fn __aexit__")[0]
        self.assertIn('if !slf.valid', entry_body)
        self.assertIn('AuthenticationError::new_err("session closed")', entry_body)

    def test_context_future_tail_is_exact(self):
        # The previous candidate accidentally left an unmatched trailing brace.
        tail = SESSION.read_text().split("fn context_future<", 1)[1]
        self.assertEqual(tail.count("{"), 1)
        self.assertEqual(tail.count("}"), 1)
        self.assertTrue(tail.rstrip().endswith('.call_method0("create_future")\n}'))

    def test_factory_and_examples_match(self):
        runtime = RUNTIME.read_text()
        self.assertIn("fn session_async(&self) -> PyResult<AsyncSession>", runtime)
        for source in (runtime, SESSION.read_text()):
            self.assertIn("async with runtime.session_async() as session:", source)
            self.assertNotIn("async with await runtime.session_async()", source)

    def test_stubs_match_factory_and_context_protocol(self):
        module = ast.parse(STUB.read_text())
        classes = {node.name: node for node in module.body if isinstance(node, ast.ClassDef)}
        for cls, name, expected in (
            ("Runtime", "session_async", "AsyncSession"),
            ("AsyncSession", "__aenter__", "Awaitable[AsyncSession]"),
            ("AsyncSession", "__aexit__", "Awaitable[bool]"),
        ):
            method = next(
                node for node in classes[cls].body
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == name
            )
            self.assertIsInstance(method, ast.FunctionDef)
            self.assertEqual(ast.unparse(method.returns), expected)
        imports = [node for node in module.body if isinstance(node, ast.ImportFrom) and node.module == "typing"]
        self.assertTrue(any(alias.name == "Awaitable" for node in imports for alias in node.names))

    def test_inference_still_checks_local_state_and_secure_facade(self):
        infer = SESSION.read_text().split("#[pymethods]\nimpl AsyncSession {")[1].split("fn __aenter__")[0]
        self.assertIn("if !self.valid", infer)
        self.assertIn(".validate(&token)", infer)
        self.assertIn(".infer(&model_id, &prompt, &rust_params)", infer)
        self.assertIn("pyo3_async_runtimes::tokio::future_into_py", infer)


if __name__ == "__main__":
    unittest.main()
