import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import qwen4_functional as journey


class OutputTests(unittest.TestCase):
    def test_paths(self):
        with tempfile.TemporaryDirectory() as temp, contextlib.redirect_stderr(io.StringIO()), \
                contextlib.redirect_stdout(io.StringIO()), patch.object(journey, "Run") as runner:
            base = Path(temp)
            binary = base / "gg-core-cli.exe"
            binary.write_bytes(b"original")
            receipt = base / "result.json"
            log = base / "run.log"

            def run(out, daemon_log):
                return journey.main(["--binary", str(binary), "--model", "fixture",
                                     "--receipt", str(out), "--daemon-log", str(daemon_log)])

            for pair in [(binary, log), (receipt, binary), (receipt, receipt)]:
                with self.assertRaises(SystemExit) as raised:
                    run(*pair)
                self.assertEqual(raised.exception.code, 2)
                self.assertFalse(receipt.exists())
                self.assertEqual(binary.read_bytes(), b"original")
            self.assertEqual(run(receipt, log), 1)
            self.assertEqual(json.loads(receipt.read_text())["verdict"], "FAIL")
            self.assertEqual(log.read_bytes(), b"")
            runner.assert_not_called()
