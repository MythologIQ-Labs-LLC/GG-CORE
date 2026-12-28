"""Model-free external-consumer regressions for the AsyncSession protocol.

Install the wheel first; GG_CORE_REQUIRE_PY_FIXTURES=1 makes its absence fail.
Runs with unittest or pytest, using no model artifacts or third-party fixtures.
"""
import asyncio
import inspect
import os
import tempfile
import unittest

try:
    import gg_core
except ImportError as exc:
    gg_core = None
    IMPORT_ERROR = str(exc)


class AsyncSessionContextTest(unittest.TestCase):
    def setUp(self):
        if gg_core is None:
            reason = f"gg_core wheel not installed: {IMPORT_ERROR}"
            if os.environ.get("GG_CORE_REQUIRE_PY_FIXTURES") == "1":
                self.fail(reason)
            self.skipTest(reason)

        base = tempfile.TemporaryDirectory()
        self.addCleanup(base.cleanup)
        self.runtime = gg_core.Runtime(
            auth_token="async-context-test-token", base_path=base.name
        )

    async def assert_closed(self, session):
        with self.assertRaises(gg_core.AuthenticationError):
            await session.infer("nonexistent-model", "Hello")
        with self.assertRaises(gg_core.AuthenticationError):
            async with session:
                self.fail("closed session re-entered")

    def test_awaitable_identity_and_false(self):
        async def check():
            session = self.runtime.session_async()
            self.assertIsInstance(session, gg_core.AsyncSession)
            self.assertFalse(inspect.isawaitable(session))
            entered = session.__aenter__()
            self.assertTrue(inspect.isawaitable(entered))
            self.assertIs(await entered, session)
            exited = session.__aexit__(None, None, None)
            self.assertTrue(inspect.isawaitable(exited))
            self.assertIs(await exited, False)
            await self.assert_closed(session)

        asyncio.run(check())

    def test_normal_exit_closes_only_this_session(self):
        async def check():
            first = self.runtime.session_async()
            second = self.runtime.session_async()
            async with first as entered:
                self.assertIs(entered, first)
            await self.assert_closed(first)
            async with second as entered:
                self.assertIs(entered, second)
                # A missing model must yield inference error, not closed/auth
                # error: first session exit must preserve second's live token.
                with self.assertRaises(gg_core.InferenceError):
                    await second.infer("nonexistent-model", "Hello")
            await self.assert_closed(second)

        asyncio.run(check())

    def test_body_exception_is_not_suppressed(self):
        async def check():
            session = self.runtime.session_async()
            expected = ValueError("body failure")
            with self.assertRaises(ValueError) as caught:
                async with session:
                    raise expected
            self.assertIs(caught.exception, expected)
            await self.assert_closed(session)

        asyncio.run(check())

    def test_body_cancellation_is_not_suppressed(self):
        async def check():
            session = self.runtime.session_async()
            entered = asyncio.Event()

            async def body():
                async with session:
                    entered.set()
                    await asyncio.Future()

            task = asyncio.create_task(body())
            try:
                await asyncio.wait_for(entered.wait(), timeout=5)
                task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await task
            finally:
                if not task.done():
                    task.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await task
            await self.assert_closed(session)

        asyncio.run(check())

    def test_exit_and_entry_work_on_separate_running_loops(self):
        session = self.runtime.session_async()

        async def enter():
            self.assertIs(await session.__aenter__(), session)

        async def exit_context():
            self.assertIs(await session.__aexit__(None, None, None), False)
            await self.assert_closed(session)

        asyncio.run(enter())
        asyncio.run(exit_context())


if __name__ == "__main__":
    unittest.main()
