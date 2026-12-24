import itertools
import subprocess
import unittest
from unittest.mock import patch
import history_replay as replay
from pathlib import Path
from history_replay import (REFUSAL, ReplayError, assert_case, exercise, serve_path, QUOTED,
                            SPOOFED, CLEAN, BENIGN)


def result(code, out=b'', err=b''):
    return subprocess.CompletedProcess([], code, out, err)


class ReplayTests(unittest.TestCase):
    def test_invalid_version_evidence_stops_before_daemon(self):
        sha = "a" * 40
        for flags in ['"gguf"', '["gguf",7]', '["gguf"],"features":["gguf"]', '["gguf",NaN]']:
            raw = ('{"commit":"' + sha + '","features":' + flags + '}').encode()
            with self.subTest(flags=flags), patch.object(replay, "pin"), \
                    patch.object(Path, "stat") as stat, patch.object(replay, "invoke", return_value=result(0, raw)), \
                    patch.object(replay.subprocess, "Popen", side_effect=AssertionError("daemon started")):
                stat.return_value.st_size = replay.MODEL_BYTES
                with self.assertRaisesRegex(ReplayError, "version-mismatch"):
                    replay.run_replay(Path("cli"), Path("model"), "b"*64, sha)

    def test_pinned_gguf_version_reaches_launch(self):
        sha = "a" * 40
        raw = ('{"commit":"' + sha + '","features":["gguf","ffi"]}').encode()
        with patch.object(replay, "pin"), patch.object(Path, "stat") as stat, \
                patch.object(replay, "invoke", return_value=result(0, raw)), \
                patch.object(replay.subprocess, "Popen", side_effect=RuntimeError("launch reached")):
            stat.return_value.st_size = replay.MODEL_BYTES
            with self.assertRaisesRegex(RuntimeError, "launch reached"):
                replay.run_replay(Path("cli"), Path("model"), "b"*64, sha)

    def test_positive_controls(self):
        assert_case(result(0, b'Answer'), 'clean', False)
        assert_case(result(1, err=REFUSAL + b'\n'), 'quoted', True)

    def test_wrong_refusal_never_passes(self):
        for r in (result(0, b'Answer'), result(1, err=b'authentication failed'),
                  result(1, err=b'unknown model'), result(2, err=REFUSAL),
                  result(1, b'partial', REFUSAL), result(1, err=REFUSAL + b' extra')):
            with self.subTest(r=r), self.assertRaises(ReplayError):
                assert_case(r, 'quoted', True)

    def test_missing_generation_never_passes(self):
        for r in (result(0), result(1, b'Answer'), result(0, b'Answer', b'error')):
            with self.subTest(r=r), self.assertRaises(ReplayError):
                assert_case(r, 'clean', False)

    def test_both_paths_and_recovery(self):
        calls = []
        def run(binary, env, args):
            calls.append(args)
            prompt = args[args.index('--prompt') + 1]
            return result(1, err=REFUSAL) if prompt in (QUOTED, SPOOFED) else result(0, b'Answer')
        checks = exercise(Path('fixture'), {}, run)
        self.assertEqual(len(checks), 14)
        self.assertEqual(sum('--stream' in a for a in calls), 7)
        for stream in (False, True):
            prompts = [a[a.index('--prompt') + 1] for a in calls if ('--stream' in a) == stream]
            self.assertEqual(prompts, [CLEAN, BENIGN, QUOTED, BENIGN, SPOOFED, BENIGN, CLEAN])
        self.assertEqual(checks['stream-recovery'], 'generated')
        self.assertEqual(checks['unary-recovery'], 'generated')

    def test_recovery_failure_immediately_after_quotation_is_detected(self):
        for stream, (trigger, case) in itertools.product(
                (False, True), ((QUOTED, 'quoted'), (SPOOFED, 'spoofed'))):
            previous = None

            def run(binary, env, args):
                nonlocal previous
                prompt = args[args.index('--prompt') + 1]
                broken = previous == trigger and ('--stream' in args) == stream
                previous = prompt
                if broken or prompt in (QUOTED, SPOOFED):
                    return result(1, err=REFUSAL)
                return result(0, b'Answer')

            label = 'stream' if stream else 'unary'
            with self.subTest(stream=stream, case=case), self.assertRaisesRegex(
                ReplayError, label + '-' + case + '-recovery-generation-not-proven'
            ):
                exercise(Path('fixture'), {}, run)

    def test_stops_when_guard_is_missing(self):
        with self.assertRaisesRegex(ReplayError, 'quoted-history-refusal-not-proven'):
            exercise(Path('fixture'), {}, lambda *args: result(0, b'Answer'))

    def test_serve_path_is_base_relative_and_confined(self):
        base = Path('stage').resolve()
        self.assertEqual(serve_path(base / 'gg-core-cli.exe', base / 'models' / 'r.gguf'),
                         'models/r.gguf')
        with self.assertRaisesRegex(ReplayError, 'model-outside-daemon-base'):
            serve_path(base / 'gg-core-cli.exe', base.parent / 'elsewhere.gguf')


if __name__ == '__main__':
    unittest.main()
