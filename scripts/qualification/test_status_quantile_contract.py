import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from status_quantile_contract import check_packaged_status, digest, validate_status

MACHINE = '{"health":"healthy","requests":{"avg_latency_ms":42,"p50_latency_ms":null,"p95_latency_ms":null,"p99_latency_ms":null}}'
HUMAN = '  Latency:  Avg 42.0ms  P50 N/A  P95 N/A  P99 N/A\n'


class QuantileContractTests(unittest.TestCase):
    def test_positive(self):
        validate_status(MACHINE, HUMAN)

    def test_json_negatives(self):
        for text in (MACHINE.replace('null', '0', 1),
                     MACHINE.replace('"p50_latency_ms":null,', ''),
                     MACHINE.replace('"p50_latency_ms":null', '"p50_latency_ms":0,"p50_latency_ms":null'),
                     MACHINE.replace('42', 'true'), MACHINE.replace('42', '1e999'),
                     MACHINE.replace('42', '-1'), MACHINE.replace('42', 'NaN'),
                     MACHINE.replace('healthy', 'degraded'), '[]', '{'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_status(text, HUMAN)

    def test_human_negatives(self):
        for text in (HUMAN.replace('P50 N/A', 'P50 0.0ms'), HUMAN + HUMAN,
                     HUMAN.replace('P99 N/A', ''), ''):
            with self.subTest(text=text), self.assertRaises(ValueError):
                validate_status(MACHINE, text)

    def test_invocation_and_hash(self):
        with tempfile.TemporaryDirectory() as temp:
            binary = Path(temp) / 'cli'
            binary.write_bytes(b'fixture')
            sha = digest(binary)
            def respond(args, **kwargs):
                self.assertEqual(args[0], str(binary.resolve()))
                self.assertEqual(kwargs['env']['GG_CORE_SOCKET_PATH'], 'fixture-socket')
                self.assertNotIn('GG_CORE_ALLOW_INSECURE_NO_AUTH', kwargs['env'])
                return subprocess.CompletedProcess(args, 0, MACHINE if '--json' in args else HUMAN, '')
            with patch.dict(os.environ, {'CORE_AUTH_TOKEN': 'fixture', 'GG_CORE_ALLOW_INSECURE_NO_AUTH': '1'}), patch('status_quantile_contract.subprocess.run', side_effect=respond) as run:
                receipt = check_packaged_status(binary, sha, 'fixture-socket')
                self.assertEqual(run.call_count, 2)
                self.assertFalse(receipt['release_qualified'])
                self.assertFalse(receipt['daemon_identity_verified'])
                with self.assertRaises(ValueError):
                    check_packaged_status(binary, '0' * 64, 'fixture-socket')
                self.assertEqual(run.call_count, 2)
            with patch.dict(os.environ, {'CORE_AUTH_TOKEN': 'fixture'}):
                def tamper(args, **kwargs):
                    binary.write_bytes(b'changed')
                    return subprocess.CompletedProcess(args, 0, MACHINE, '')
                with patch('status_quantile_contract.subprocess.run', side_effect=tamper), self.assertRaises(ValueError):
                    check_packaged_status(binary, sha, 'fixture-socket')

    def test_process_failure(self):
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {'CORE_AUTH_TOKEN': 'fixture'}):
            binary = Path(temp) / 'cli'
            binary.write_bytes(b'fixture')
            for code, stderr in ((1, ''), (0, 'diagnostic')):
                with patch('status_quantile_contract.subprocess.run', return_value=subprocess.CompletedProcess([], code, MACHINE, stderr)), self.assertRaises(ValueError):
                    check_packaged_status(binary, digest(binary), 'fixture-socket')


if __name__ == '__main__':
    unittest.main()
