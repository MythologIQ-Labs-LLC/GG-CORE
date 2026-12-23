"""Step wiring, daemon-log and receipt-input controls for the journey (no binary needed)."""
import subprocess
import unittest
from unittest.mock import patch

import journey_cli as cli
import standalone_journey as sj


class FakeCli:
    """Answers each CLI call from the first table key found in its arguments."""
    def __init__(self, table):
        self.table, self.calls = table, []

    def __call__(self, binary, env, args, **kw):
        self.calls.append((args, env))
        for key, reply in self.table.items():
            if key in args:
                return subprocess.CompletedProcess([], *reply)
        return subprocess.CompletedProcess([], 0, b"text", b"")


class StepWiring(unittest.TestCase):
    """Each refusal step demands its own reason: swapping two reasons must fail."""
    GOOD = {"intruder": (1, b"", b"authentication failed: Invalid handshake token"),
            "../outside.gguf": (1, b"", b"path rejected: Model path not allowed: x"),
            "other": (1, b"operation_id: x", b"Server error 409: operation_id was already used"),
            "models": (1, b"", b"Model error: model must be a regular file")}

    def journey(self):
        j = sj.Journey(None, {"model_a": {"id": "qa", "path": "a"},
                              "model_b": {"id": "sm", "path": "b"}}, None, {"CORE_AUTH_TOKEN": "t"})
        j.ops["forward"] = "f" * 64
        return j

    def run_step(self, name, table):
        fake = FakeCli(table)
        with patch.object(cli, "invoke", fake), \
                patch.object(cli, "list_models", return_value={"qa": (1, "ready")}):
            getattr(self.journey(), name)()
        return fake

    def test_steps_pass_only_with_their_own_reason(self):
        for name in ("auth_refusals", "path_refusals", "reused_operation"):
            self.run_step(name, self.GOOD)
        swaps = {"auth_refusals": "intruder", "path_refusals": "../outside.gguf",
                 "reused_operation": "other"}
        wrong = [(1, b"", b"Model error: model must be a regular file"), (3221225477, b"", b""),
                 (1, b"", b"authentication failed: Connection limit reached"), (0, b"", b"")]
        for name, key in swaps.items():
            for reply in wrong:
                with self.assertRaises(cli.JourneyError, msg=(name, reply)):
                    self.run_step(name, dict(self.GOOD, **{key: reply}))

    def test_directory_refusal_does_not_accept_the_traversal_reason(self):
        with self.assertRaisesRegex(cli.JourneyError, "directory-not-refused"):
            self.run_step("path_refusals", dict(self.GOOD, models=self.GOOD["../outside.gguf"]))

    def test_auth_cases_use_a_wrong_and_a_missing_token(self):
        fake = self.run_step("auth_refusals", self.GOOD)
        tokens = [env.get("CORE_AUTH_TOKEN") for _, env in fake.calls]
        self.assertEqual(tokens[1], None)
        self.assertNotIn(tokens[0], (None, "t"))

    def test_switch_requires_source_refused_as_not_loaded(self):
        j = self.journey()
        gone = (1, b"", b"Error: Protocol error: Model not loaded: qa")
        self.switch_with(j, gone)
        for reply in ((3221225477, b"", b""), (0, b"text", b"")):
            with self.assertRaisesRegex(cli.JourneyError, "source-still-served"):
                self.switch_with(j, reply)

    def switch_with(self, j, reply):
        fake = FakeCli({"switch": (0, b"", b""), "qa": reply})
        with patch.object(cli, "invoke", fake), patch.object(cli, "wait_ready"), \
                patch.object(cli, "list_models", return_value={"qa": (1, "ready")}):
            j.switch(j.a, j.b, "forward")

    def test_model_a_is_driven_through_its_declared_template(self):
        j = self.journey()
        j.a_template = "chatml"
        fake = FakeCli({})
        with patch.object(cli, "invoke", fake):
            j.serves_a("x", stream=True)
            j.concurrency()
        self.assertEqual(len(fake.calls), 4)
        for args, _ in fake.calls:
            self.assertEqual(args[args.index("--chat-template") + 1], "chatml")

    def test_drain_refusal_needs_the_reason_and_a_live_stream(self):
        import contextlib
        from types import SimpleNamespace
        import journey_typed as typed
        j = self.journey()
        j.serves_a = lambda code, **kw: None
        for reply, alive, ok in (((1, b"still serving", b""), True, True),
                                 ((1, b"other refusal", b""), True, False),
                                 ((0, b"still serving", b""), True, False),
                                 ((1, b"still serving", b""), False, False)):
            held = contextlib.nullcontext(SimpleNamespace(poll=lambda: None if alive else 0))
            with patch.object(cli, "invoke", FakeCli({"switch": reply})), \
                    patch.object(cli, "held_stream", return_value=held), \
                    patch.object(cli, "list_models", return_value={"qa": (1, "ready")}):
                if ok:
                    typed.drain_refusal(j)
                    continue
                with self.assertRaisesRegex(cli.JourneyError, "drain-timeout-not-refused"):
                    typed.drain_refusal(j)


class DaemonLog(unittest.TestCase):
    def test_log_is_never_the_receipt_and_token_in_log_fails(self):
        import tempfile
        from pathlib import Path
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        with self.assertRaisesRegex(cli.JourneyError, "daemon-log-is-receipt"):
            cli.open_log(root / "r.json", root / "." / "r.json")
        self.assertIs(cli.open_log(None, root / "r.json"), subprocess.DEVNULL)
        log = root / "d.log"
        log.write_bytes(b"x" * (1 << 20) + b"sec")
        with open(log, "ab") as more:
            more.write(b"ret-token tail")
        self.assertTrue(cli.log_holds(log, "secret-token"))  # spans a read boundary
        self.assertFalse(cli.log_holds(log, "absent"))
        with self.assertRaisesRegex(cli.JourneyError, "daemon-log-holds-token"):
            cli.finish_daemon(None, 1, log, "secret-token")
        try:
            raise KeyError("original")
        except KeyError:
            cli.finish_daemon(None, 1, log, "secret-token")  # never masks an error in flight

    def test_all_four_gates_accept_a_daemon_log(self):
        import history_replay, structured_cli_gate, typed_onnx_packaged_acceptance
        for module in (sj, history_replay, structured_cli_gate, typed_onnx_packaged_acceptance):
            source = open(module.__file__, encoding="utf-8").read()
            self.assertIn("--daemon-log", source, module.__name__)
            self.assertIn("open_log(", source if module is not structured_cli_gate
                          else open(sj.__file__, encoding="utf-8").read())


class InputRecord(unittest.TestCase):
    def test_records_pinned_hashes_and_declared_templates(self):
        from journey_spec import input_record
        spec = {"model_a": {"sha256": "a" * 64, "chat_template": "chatml"},
                "model_b": {"sha256": "b" * 64},
                "onnx_embedding": {"path_sha256": "c", "manifest_sha256": "d",
                                   "tokenizer_sha256": "e", "path": "secret/path"}}
        record = input_record(spec)
        self.assertEqual(record["model_a"], {"sha256": "a" * 64, "chat_template": "chatml"})
        self.assertEqual(record["model_b"], {"sha256": "b" * 64, "chat_template": None})
        self.assertEqual(record["onnx_embedding"],
                         {"path_sha256": "c", "manifest_sha256": "d", "tokenizer_sha256": "e"})
        self.assertNotIn("onnx_classifier", record)
        for bad in (["chatml"], {"a": 1}, 7):
            spec["model_a"]["chat_template"] = bad
            with self.assertRaisesRegex(cli.JourneyError, "chat-template-unknown-id"):
                input_record(spec)


if __name__ == "__main__":
    unittest.main()
