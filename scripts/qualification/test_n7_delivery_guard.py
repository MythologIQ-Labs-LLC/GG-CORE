"""Model-free N7 entrypoint and evidence-custody regressions (not D2 acceptance)."""
import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import host_load_sampler as host
import n7_assemble as asm
import n7_stop_stage_report as gate
import stop_cpu_equivalence as eq

HERE = Path(__file__).resolve().parent
TAG = "candidate-ctx8192-t1"
ROLE = "daemon:" + TAG


def proc(pid, role, ticks):
    return {"role": role, "pid": pid, "cpuTicks": ticks, "alive": True}


def sample(idle=0, kernel=0, user=0, processes=()):
    return dict(system=dict(idleTicks=idle, kernelTicks=kernel, userTicks=user),
                processes=list(processes))


def pair():
    return (sample(processes=[proc(10, ROLE, 100)]),
            sample(600, 800, 200, [proc(10, ROLE, 400)]))


class Entrypoints(unittest.TestCase):
    def test_isolated_cli_from_unrelated_cwd_and_pythonpath(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("host_load_sampler.py", "n7_stop_stage_report.py"):
                (root / name).write_text("raise RuntimeError('untrusted cwd/PYTHONPATH')\n")
            env = dict(os.environ, PYTHONPATH=str(root))
            result_path = root / "in.jsonl"
            result_path.write_text(json.dumps(dict(kind="throughput", tag=TAG, rep=0,
                                                    ok=True, ms=5)) + "\n", encoding="utf-8")
            output = root / "out.jsonl"
            commands = ([str(HERE / "n7_assemble.py"), "combine", str(output), str(result_path)],
                        [str(HERE / "n7_d2_screen.py"), "--help"])
            for args in commands:
                result = subprocess.run([sys.executable, "-I", *args], cwd=root, env=env,
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(asm.read_clean_jsonl(output)[0]["tag"], TAG)

    def test_existing_and_dangling_symlink_output_not_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            existing = root / "existing"
            existing.write_text("original")
            with self.assertRaises(gate.BadInput):
                asm._write(existing, "replacement")
            self.assertEqual(existing.read_text(), "original")
            link, target = root / "link", root / "target"
            try:
                link.symlink_to(target)
            except (OSError, NotImplementedError):
                self.skipTest("symlink capability unavailable")
            with self.assertRaises(gate.BadInput):
                asm._write(link, "replacement")
            self.assertFalse(target.exists())


class ReceiptParsing(unittest.TestCase):
    def test_ambiguous_jsonl_refused_by_assembly_and_d2_gate(self):
        cases = (
            '{"kind":"decodeCancel","kind":"throughput"}',
            '{"kind":"x","details":{"ok":false,"ok":true}}',
            '{"kind":"x","n":NaN}',
            '{"kind":"x","n":Infinity}',
            '{"kind":"x","n":1e999}',
        )
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "results.jsonl"
            for value in cases:
                with self.subTest(value=value):
                    path.write_text(value + "\n", encoding="utf-8")
                    with self.assertRaises(gate.BadInput):
                        asm.read_clean_jsonl(path)
                    with self.assertRaises(gate.BadInput):
                        gate.load_jsonl(path, "results")
            path.write_text('{"kind":"x","n":1.25}\n', encoding="utf-8")
            self.assertEqual(gate.load_jsonl(path, "results")[0]["n"], 1.25)
            self.assertEqual(asm.read_clean_jsonl(path)[0]["n"], 1.25)

    def test_malformed_ambiguous_stop_trace_is_not_silently_skipped(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "daemon.err"
            good = '{"target":"gg_core::stop","timestamp":"1.0s","fields":{"request_id":1}}'
            for bad in (
                '{"target":"gg_core::stop","timestamp":"1.0s","fields":{"request_id":1,"request_id":2}}',
                '{"target":"gg_core::stop","timestamp":"1.0s","fields":{"last_decode_ms":NaN}}',
                '{"target":"gg_core::stop","timestamp":"1.0s",',
            ):
                with self.subTest(bad=bad):
                    path.write_text(good + "\n" + bad + "\n", encoding="utf-8")
                    with self.assertRaises(gate.BadInput):
                        gate.parse_err(path)
            path.write_text('{ordinary native diagnostic}\n' + good + "\n", encoding="utf-8")
            self.assertEqual(len(gate.parse_err(path)), 1)


class HostLoadCustody(unittest.TestCase):
    def load(self, begin, end):
        return host.external_load(begin, end, [ROLE], [ROLE])

    def test_valid_counters_still_report_100_other_ticks(self):
        r = self.load(*pair())
        self.assertEqual((r["pct"], r["busyTicks"], r["excludedTicks"]), (10.0, 400, 300))

    def test_duplicate_pid_even_same_role_refused(self):
        begin, end = pair()
        for role in (ROLE, "harness"):
            with self.subTest(role=role):
                mutated = copy.deepcopy(end)
                mutated["processes"].append(proc(10, role, 400))
                r = self.load(begin, mutated)
                self.assertIsNone(r["pct"])
                self.assertTrue(r["reasons"])

    def test_pid_cannot_change_roles_or_required_daemon_identity(self):
        begin, end = pair()
        for processes in ([proc(10, "harness", 400)],
                          [proc(11, ROLE, 400)],
                          [proc(10, "harness", 400), proc(11, ROLE, 400)]):
            with self.subTest(processes=processes):
                r = self.load(begin, dict(end, processes=processes))
                self.assertIsNone(r["pct"])

    def test_optional_pid_role_alias_across_snapshots_refused(self):
        begin, end = pair()
        begin["processes"].append(proc(11, "harness", 10))
        end["processes"].append(proc(11, "observer", 20))
        result = host.external_load(begin, end, [ROLE, "observer"], [ROLE])
        self.assertIsNone(result["pct"])

    def test_unknown_host_sampler_not_admitted_to_comparison(self):
        begin, end = pair()
        row = dict(tag=TAG, hostLoadSample=dict(sampler="unknown", valid=True, begin=begin, end=end))
        self.assertIsNone(asm.host_load_pct(row, ["daemon"])[0])
        row["hostLoadSample"]["sampler"] = "system-times-v1"
        self.assertEqual(asm.host_load_pct(row, ["daemon"])[0], 10.0)

    def test_required_role_missing_initial_snapshot_refused(self):
        begin, end = pair()
        r = self.load(dict(begin, processes=[]), end)
        self.assertIsNone(r["pct"])

    def test_two_distinct_processes_cannot_claim_required_daemon_role(self):
        begin, end = pair()
        begin["processes"].append(proc(11, ROLE, 100))
        end["processes"].append(proc(11, ROLE, 150))
        self.assertIsNone(self.load(begin, end)["pct"])

    def test_hidden_inconsistent_system_component_refused(self):
        # Total can look positive and idle <= total despite one component regressing.
        for begin, end in ((sample(0, 200, 100), sample(100, 100, 600)),
                           (sample(0, 100, 300), sample(100, 600, 200)),
                           (sample(), sample(200, 100, 400))):
            with self.subTest(begin=begin, end=end):
                result = host.external_load(begin, end, [])
                self.assertIsNone(result["pct"])
                self.assertTrue(result["reasons"])

    def test_no_rounding_into_ten_percent_diagnostic_limit(self):
        result = host.external_load(sample(), sample(899999, 1000000, 0), [])
        self.assertGreater(result["pct"], 10)
        self.assertTrue(any("host load" in p for p in eq.block_problems(
            [{"label": label, "hostLoadPct": result["pct"]} for label in "ABBA"])))

    def test_true_negative_accounting_residue_not_clamped(self):
        begin, end = pair()
        end["processes"][0]["cpuTicks"] = 600
        self.assertEqual(self.load(begin, end)["pct"], -10.0)


if __name__ == "__main__":
    unittest.main()
