# #112: AsyncSession context-manager repair (isolated candidate)

- Scope: OD-9 Python async context-manager defect only. The existing historical
  embedded contract baseline remains a record of the unfixed baseline.
- Source anchor: `ca35e642c6c9e65dc80bffd3c3f1eaca5bed3835`.
- Implementation: retain the immediate, authenticated `Runtime.session_async()`
  factory; return resolved futures on the caller's running asyncio loop from
  both native async context hooks. Entry yields the same session instance;
  exit marks that session locally closed before producing the false result,
  preserving body exceptions/cancellation. Closed sessions cannot be reopened.
- Do not change the existing inference authorization and secure façade path.
  Exit does not revoke other sessions, cancel inference already admitted, or
  introduce new token lifetime semantics. The sync session lifecycle error
  taxonomy remains a separate compatibility decision/fix plan; do not bundle it.
- Public use: `async with runtime.session_async() as session:`; await
  `session.infer(...)` inside the body. No await on the factory. The stubs
  describe the native context hooks as returning awaitables.
- Evidence: syntax/source contract tripwire is not a compiled wheel test.
  Qualify the exact candidate by running the model-free external-consumer suite
  with a built candidate wheel; require the fixture flag so absence fails.
  Cover identity, true awaitability, independent sessions, use-after-exit,
  exception propagation, task cancellation, and successive event loops.
- Example qualification command after installing an exact-candidate wheel:
  `GG_CORE_REQUIRE_PY_FIXTURES=1 python -m unittest discover -s core-runtime/python/tests -p test_async_session_context.py -v`.
- Separate plan audit/acceptance and native qualification remain required;
  this research candidate is not a release or integration authorization.
