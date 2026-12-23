"""Negative controls for the standalone journey harness (no binary needed)."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import journey_cli as cli
import standalone_journey as sj


REAL_TEMPLATE = sj.template.chat_template


def listing(*entries):
    return json.dumps({"models": [dict(name=n, handle_id=h, state=s) for n, h, s in entries]}).encode()


class ParseModels(unittest.TestCase):
    def test_conflicting_model_states_rejected(self):
        raw = b'{"models":[{"name":"qa","handle_id":1,"state":"loading","state":"ready"}]}'
        with self.assertRaises(cli.JourneyError):
            cli.parse_models(raw)

    def test_accepts_ready_listing(self):
        self.assertEqual(cli.parse_models(listing(("qa", 1, "ready"))), {"qa": (1, "ready")})

    def test_keys_by_model_id_not_file_stem(self):
        payload = json.dumps({"models": [dict(name="model", model_id="minilm", handle_id=2,
                                              state="ready")]}).encode()
        self.assertEqual(cli.parse_models(payload), {"minilm": (2, "ready")})

    def test_rejects_malformed(self):
        for bad in (b"not json", b"{}", json.dumps({"models": [1]}).encode(),
                    listing(("qa", 0, "ready")), listing(("qa", 1, "ready"), ("qa", 2, "ready"))):
            with self.assertRaises(cli.JourneyError):
                cli.parse_models(bad)


class Refused(unittest.TestCase):
    def res(self, code, err=b""):
        return subprocess.CompletedProcess([], code, b"", err)

    def test_zero_exit_is_never_a_refusal(self):
        self.assertFalse(cli.refused(self.res(0, b"Invalid handshake token"), (cli.AUTH,)))

    def test_reason_is_always_required(self):
        self.assertFalse(cli.refused(self.res(1, b"other"), (cli.AUTH,)))
        self.assertTrue(cli.refused(self.res(1, b"authentication failed: Authentication error: INVALID handshake token"), (cli.AUTH,)))
        with self.assertRaises(ValueError):
            cli.refused(self.res(1, b"Invalid handshake token"), ())

    def test_crash_or_other_exit_code_is_not_a_refusal(self):
        for code in (2, 101, -1073741819, 3221225477):
            self.assertFalse(cli.refused(self.res(code, b"Invalid handshake token"), (cli.AUTH,)))

    def test_not_served_needs_the_not_loaded_reason_and_no_output(self):
        gone = self.res(1, b"Error: Protocol error: Model not loaded: qa\n")
        crash = self.res(3221225477, b"")
        other = self.res(1, b"Error: Connection failed")
        leaked = subprocess.CompletedProcess([], 1, b"text", b"Model not loaded: qa")
        with patch.object(cli, "invoke", return_value=gone):
            cli.require_not_served(None, {}, ["infer"], "still-served")
        for bad in (crash, other, leaked, self.res(0, b"")):
            with patch.object(cli, "invoke", return_value=bad):
                with self.assertRaisesRegex(cli.JourneyError, "still-served"):
                    cli.require_not_served(None, {}, ["infer"], "still-served")


    def test_connection_limit_rejection_is_not_an_auth_refusal(self):
        capped = self.res(1, b"Error: Protocol error: authentication failed: Connection limit reached")
        self.assertFalse(cli.refused(capped, (cli.AUTH,)))


class GenerationTemplate(unittest.TestCase):
    def test_template_is_explicit_and_raw_default_preserved(self):
        reply = subprocess.CompletedProcess([], 0, b"generated", b"")
        with patch.object(cli, "invoke", return_value=reply) as invoke:
            cli.require_infer(None, {}, "smol", "target", chat_template="chatml")
            self.assertEqual(invoke.call_args.args[2][-2:], ["--chat-template", "chatml"])
            cli.require_infer(None, {}, "qwen", "source")
            self.assertNotIn("--chat-template", invoke.call_args.args[2])

    def test_empty_completion_still_fails_with_template(self):
        reply = subprocess.CompletedProcess([], 0, b"\n", b"")
        with patch.object(cli, "invoke", return_value=reply):
            with self.assertRaisesRegex(cli.JourneyError, "target-does-not-serve"):
                cli.require_infer(None, {}, "smol", "target-does-not-serve",
                                  chat_template="chatml")


class WaitReady(unittest.TestCase):
    def test_timeout_reports_last_reason(self):
        clock = iter(range(0, 100, 10))
        orig = cli.list_models
        cli.list_models = lambda b, e: {"qa": (1, "loading")}
        try:
            with self.assertRaisesRegex(cli.JourneyError, "ready-timeout-set-or-state-mismatch"):
                cli.wait_ready(None, None, None, ["qa"], 25, sleep=lambda s: None,
                               clock=lambda: next(clock))
        finally:
            cli.list_models = orig


class Verdict(unittest.TestCase):
    def test_not_run_is_not_pass(self):
        complete = dict.fromkeys(sj.SEQUENCE, "PASS")
        self.assertEqual(sj.verdict(complete), "PASS")
        self.assertEqual(sj.verdict(dict(complete, typed_onnx="NOT_RUN:no-onnx-fixture")), "INCOMPLETE")
        self.assertEqual(sj.verdict(dict(complete, typed_onnx="FAIL:x")), "FAIL")

    def test_missing_or_extra_steps_are_not_pass(self):
        complete = dict.fromkeys(sj.SEQUENCE, "PASS")
        self.assertEqual(sj.verdict({}), "INCOMPLETE")
        self.assertEqual(sj.verdict({"identity": "PASS"}), "INCOMPLETE")
        for missing in sj.SEQUENCE:
            with self.subTest(missing=missing):
                self.assertEqual(sj.verdict({k: v for k, v in complete.items() if k != missing}), "INCOMPLETE")
        self.assertEqual(sj.verdict(dict(complete, unexpected="PASS")), "INCOMPLETE")
        self.assertEqual(sj.verdict({"identity": "FAIL:x"}), "FAIL")


class Identity(unittest.TestCase):
    def test_malformed_or_mismatched_identity_fails(self):
        j = sj.Journey.__new__(sj.Journey)
        sha = "a" * 40
        j.binary, j.env, j.spec = None, {}, {"source_commit": sha}
        good = {"name": "GG-CORE", "commit": sha, "features": ["gguf", "ffi"]}
        valid = json.dumps(good).encode()
        invalid = [b"[]", b"null", b"not json", b'{"commit":"wrong",' + valid[1:]]
        for change in ({"name": "other"}, {"commit": "b"*40}, {"features": ["onnx"]},
                       {"features": "no-gguf"}, {"features": ["gguf", False]}):
            invalid.append(json.dumps(dict(good, **change)).encode())
        for rc, payload in [(0, raw) for raw in invalid] + [(1, valid)]:
            with self.subTest(rc=rc, payload=payload):
                j.results = {}
                with patch.object(cli, "invoke", return_value=subprocess.CompletedProcess([], rc, payload, b"")):
                    j.run("identity", j.identity)
                self.assertTrue(j.results["identity"].startswith("FAIL:"))
        with patch.object(cli, "invoke", return_value=subprocess.CompletedProcess([], 0, valid, b"")):
            j.run("identity", j.identity)
        self.assertEqual(j.results["identity"], "PASS")


class ClientEnv(unittest.TestCase):
    def test_endpoint_and_scrubbed_secrets(self):
        import os
        env = sj.client_env("tmpdir")
        if os.name == "nt":
            path = env["GG_CORE_SOCKET_PATH"]
            self.assertEqual(path[:2], chr(92) * 2, "Windows pipe needs the \\\\.\\ prefix")
            self.assertTrue(path.startswith(chr(92) * 2 + "." + chr(92) + "pipe" + chr(92)))
        self.assertEqual(len(env["CORE_AUTH_TOKEN"]), 64)
        self.assertFalse(any(k.startswith("GG_CORE_") and k != "GG_CORE_SOCKET_PATH" for k in env))


class Gating(unittest.TestCase):
    def journey(self, failing=()):
        j = sj.Journey.__new__(sj.Journey)
        j.results, j.ops, j.daemon, j.binary, j.env = {}, {}, None, None, {}
        j.a = j.b = {"id": "qa", "path": "p"}
        j.a_template = None
        def step(name):
            def run():
                if name in failing:
                    raise cli.JourneyError("boom")
            return run
        for attr in ("identity", "serve", "probes", "concurrency", "abort_reclaim", "auth_refusals",
                     "path_refusals", "restart_status", "reused_operation"):
            setattr(j, attr, step(attr))
        for module, names in ((sj.typed, ("typed_onnx", "typed_classify", "switch_to_onnx",
                                         "switch_from_onnx", "drain_refusal")),
                              (sj.template, ("chat_template",))):
            for name in names:
                patcher = patch.object(module, name, lambda _j, name=name: step(name)())
                patcher.start()
                self.addCleanup(patcher.stop)
        j.switch = lambda s, d, k: step("switch")()
        cli_require = cli.require_infer
        cli.require_infer = lambda *a, **k: None
        self.addCleanup(setattr, cli, "require_infer", cli_require)
        return j

    def test_failed_identity_prevents_all_dependent_execution(self):
        j = self.journey(failing=("identity",))
        j.serve = Mock(side_effect=AssertionError("unverified producer must not start"))
        with patch.object(j, "run", wraps=j.run) as run:
            r = j.run_all()
        j.serve.assert_not_called()
        self.assertEqual([call.args[0] for call in run.call_args_list], ["identity"])
        self.assertEqual(r["identity"], "FAIL:boom")
        self.assertEqual(set(r), set(sj.SEQUENCE))
        self.assertTrue(all(r[name] == "NOT_RUN:needs-identity" for name in sj.SEQUENCE[1:]))
        self.assertEqual(sj.verdict(r), "FAIL")

    def test_failed_switch_blocks_dependents_as_not_run(self):
        r = self.journey(failing=("switch",)).run_all()
        self.assertEqual(r["switch_forward"], "FAIL:boom")
        self.assertEqual(r["switch_back"], "NOT_RUN:needs-switch_forward")
        self.assertEqual(r["reused_operation"], "NOT_RUN:needs-restart_status")
        self.assertEqual(r["switch_to_onnx"], "NOT_RUN:needs-reused_operation")
        self.assertEqual(r["switch_from_onnx"], "NOT_RUN:needs-switch_to_onnx")
        self.assertEqual(r["drain_refusal"], "NOT_RUN:needs-switch_from_onnx")
        self.assertEqual(sj.verdict(r), "FAIL")

    def test_cross_backend_switch_needs_typed_onnx(self):
        r = self.journey(failing=("typed_onnx",)).run_all()
        self.assertEqual(r["reused_operation"], "PASS")
        self.assertEqual(r["switch_to_onnx"], "NOT_RUN:needs-typed_onnx")
        self.assertEqual(r["switch_from_onnx"], "NOT_RUN:needs-switch_to_onnx")

    def test_daemon_not_ready_blocks_everything_after(self):
        r = self.journey(failing=("serve",)).run_all()
        self.assertEqual(r["ready"], "FAIL:boom")
        self.assertTrue(all(v == "NOT_RUN:daemon-not-ready" for k, v in r.items()
                            if k not in ("identity", "ready")))

    def test_undeclared_chat_template_is_not_run_and_never_a_pass(self):
        j = self.journey()
        j.stage = None
        with patch.object(sj.template, "chat_template", REAL_TEMPLATE):
            r = j.run_all()
        self.assertEqual(r["chat_template"], "NOT_RUN:no-chat-template-declared")
        self.assertEqual(sj.verdict(r), "INCOMPLETE")

    def test_all_pass(self):
        r = self.journey().run_all()
        self.assertEqual(list(r), list(sj.SEQUENCE))
        self.assertEqual(sj.verdict(r), "PASS")


class GpuLayers(unittest.TestCase):
    """A CUDA cell must show from its receipt that the daemon was given GPU layers."""

    def receipt(self, module, runner, spec, **env):
        with tempfile.TemporaryDirectory() as temp:
            path, out = Path(temp) / "spec.json", Path(temp) / "receipt.json"
            path.write_text(json.dumps(spec), encoding="utf-8")
            with patch.object(module, "verify_spec", return_value=Path("cli")), \
                    patch.object(module, "runtime_receipt", return_value={}), \
                    patch.object(*runner), patch.object(sj.Journey, "stop"), \
                    patch.dict(os.environ, env), patch("builtins.print"):
                module.main(["--spec", str(path), "--receipt", str(out)])
            return json.loads(out.read_text(encoding="utf-8"))

    def test_the_count_comes_from_the_spec_only(self):
        import structured_cli_gate as gate
        spec = {"source_commit": "a" * 40, "binary_sha256": "b" * 64,
                "model_a": {"id": "a", "path": "a.gguf", "sha256": "c" * 64},
                "model_b": {"id": "b", "path": "b.gguf", "sha256": "d" * 64}}
        for module, runner in ((sj, (sj.Journey, "run_all", lambda self: {})),
                               (gate, (gate.Gate, "run", lambda self: {}))):
            with self.subTest(module=module.__name__):
                gpu = dict(spec, daemon_env={"GG_CORE_N_GPU_LAYERS": 99})
                self.assertEqual(self.receipt(module, runner, gpu)["n_gpu_layers"], "99")
                shell = self.receipt(module, runner, spec, GG_CORE_N_GPU_LAYERS="99")
                self.assertEqual(shell["n_gpu_layers"], "0")


if __name__ == "__main__":
    unittest.main()
