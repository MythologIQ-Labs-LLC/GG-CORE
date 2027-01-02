"""Controls for the #184 harness prerequisites (synthetic and model-free; no timing run).

Repetition index, first-cancel marker, clean JSONL and the OpenMP environment record; the
external host-load sampler is in test_host_load_sampler.py. The D2 limits and quiet windows
are asserted unchanged.
"""
import contextlib
import io
import json
import pathlib
import shutil
import subprocess
import tempfile
import unittest

import n7_assemble as asm
import n7_d2_screen as d2
import n7_stop_stage_report as gate
import stop_cpu_equivalence as eq
import test_stop_cpu_observer as fixtures

HERE = pathlib.Path(__file__).resolve().parent
HARNESS = (HERE / "n7_packaged_stop_tail.ps1").read_text(encoding="utf-8")
ROLES = ["daemon", "harness", "observer", "sampler"]


def snap(idle, kernel, user, **cpu):
    return {"system": {"idleTicks": idle, "kernelTicks": kernel, "userTicks": user},
            "processes": [{"role": r.replace("__", ":"), "pid": i, "cpuTicks": c, "alive": True}
                          for i, (r, c) in enumerate(cpu.items())]}


def sample(external=0, tag="a-ctx8192-t1"):
    """1000 ticks of capacity: the daemon uses 300 and other work uses ``external``."""
    role = "daemon__" + tag
    return {"sampler": "system-times-v1", "valid": True,
            "begin": snap(0, 0, 0, **{role: 50, "harness": 5}),
            "end": snap(700 - external, 800, 200, **{role: 350, "harness": 5})}


def stop_row(rep, local, sent, kind="decodeCancel", tag="a-ctx8192-t1", external=0, **extra):
    return dict(kind=kind, tag=tag, rep=rep, invocationRep=local, requestId=1000 + sent,
                stopSentUnixMs=sent, stopCpuObserver=fixtures.obs(0),
                hostLoadSample=sample(external, tag), invocationId=f"inv{sent}", **extra)


def abba_runs(groups=5, **extra):
    return [(label, [stop_row(i, 0, 10 * i, **extra)])
            for i, label in enumerate("ABBA" * groups)]


class Repetitions(unittest.TestCase):
    def runs(self, count=30):
        return [[dict(kind="invocation", repOffset=i),
                 dict(kind="identity", label="a", exe_sha256="e"),
                 dict(stop_row(i, 0, i), cancelIndexInvocation=0, cancelIndexDaemon=0),
                 dict(kind="throughput", tag="a-ctx8192-t1", rep=i, ok=True, ms=5)]
                for i in range(count)]

    def test_thirty_single_rep_invocations_are_countable(self):
        rows = asm.combine(self.runs())
        cell = asm.count_cells(rows)["a-ctx8192-t1/decodeCancel"]
        self.assertEqual((cell["observations"], cell["reps"]), (30, list(range(30))))
        self.assertEqual(sum(r["kind"] == "identity" for r in rows), 1)
        gate.validate(rows)  # no duplicate (tag, requestId)
        # Item 3: every row is the first cancel of its invocation; all stay counted.
        self.assertEqual((cell["firstInvocationCancel"], cell["firstDaemonCancel"]), (30, 30))

    def test_ambiguous_repetitions_are_refused(self):
        runs = self.runs(2)
        for field, value in (("rep", 0), ("requestId", 1000)):
            clash = [list(runs[0]), [dict(r) for r in runs[1]]]
            clash[1][2][field] = value
            self.assertRaises(gate.BadInput, asm.combine, clash)
        runs[1][1] = dict(runs[1][1], exe_sha256="other")
        self.assertRaises(gate.BadInput, asm.combine, runs)

    def test_harness_offsets_repetition_and_request_ids(self):
        self.assertIn("$rep = $RepOffset + $r", HARNESS)
        self.assertIn("$script:rid = [long]1000 + [long]1000000 * $RepOffset", HARNESS)
        self.assertNotIn("rep = $r", HARNESS)
        self.assertNotIn("$r % 3", HARNESS)

    def test_abba_cells_feed_the_existing_comparison(self):
        cells = asm.build_cells(abba_runs(), ROLES)
        blocks = cells["ctx8192-t1/decodeCancel"]
        self.assertEqual([len(b) for b in blocks], [4] * 5)
        self.assertEqual(blocks[0][0]["hostLoadPct"], 0.0)
        self.assertEqual(eq.compare_cell(blocks)["verdict"], "EQUIVALENT_DIAGNOSTIC")
        loaded = asm.build_cells(abba_runs(external=150), ROLES)["ctx8192-t1/decodeCancel"]
        self.assertEqual(loaded[0][0]["hostLoadPct"], 15.0)
        self.assertEqual(eq.compare_cell(loaded)["verdict"], "REVIEW")

    def test_no_definition_or_sample_means_review(self):
        blocks = asm.build_cells(abba_runs(), None)["ctx8192-t1/decodeCancel"]
        self.assertIsNone(blocks[0][0]["hostLoadPct"])
        self.assertEqual(eq.compare_cell(blocks)["verdict"], "REVIEW")
        runs = abba_runs()
        del runs[3][1][0]["hostLoadSample"]
        blocks = asm.build_cells(runs, ROLES)["ctx8192-t1/decodeCancel"]
        self.assertEqual(eq.compare_cell(blocks)["verdict"], "REVIEW")

    def test_incomplete_block_is_kept_and_order_is_checked(self):
        blocks = asm.build_cells(abba_runs()[:-1], ROLES)["ctx8192-t1/decodeCancel"]
        self.assertEqual(len(blocks[-1]), 3)
        self.assertEqual(eq.compare_cell(blocks)["verdict"], "REVIEW")
        runs = abba_runs()
        runs[1], runs[2] = runs[2], runs[1]
        self.assertRaises(gate.BadInput, asm.build_cells, runs, ROLES)
        legacy = abba_runs()
        del legacy[0][1][0]["invocationRep"]
        self.assertRaises(gate.BadInput, asm.build_cells, legacy, ROLES)


class WarmUpMarker(unittest.TestCase):
    def test_marker_travels_and_changes_no_verdict(self):
        plain = asm.build_cells(abba_runs(), ROLES)["ctx8192-t1/decodeCancel"]
        marked = asm.build_cells(abba_runs(cancelIndexInvocation=0, cancelIndexDaemon=3),
                                 ROLES)["ctx8192-t1/decodeCancel"]
        self.assertEqual((marked[0][0]["cancelIndexInvocation"], marked[0][0]["cancelIndexDaemon"]), (0, 3))
        self.assertNotIn("cancelIndexInvocation", plain[0][0])
        self.assertEqual(eq.compare_cell(marked), eq.compare_cell(plain))

    def test_d2_limits_and_screen_inputs_unchanged(self):
        self.assertEqual(d2.LIMITS, {"prefillCancel": (1000, 1500), "prefillDeadline": (1000, 1500),
                                     "decodeCancel": (300, 500), "streamCancel": (300, 500)})
        text = (HERE / "n7_d2_screen.py").read_text(encoding="utf-8")
        self.assertNotIn("cancelIndex", text)
        self.assertNotIn("hostLoadSample", text)
        for line in ("if ($ticks -ge 150000) { return $false }", "if ($us -ge 100001) {",
                     "if ($windows -eq 2) { return $true }"):
            self.assertIn(line, HARNESS)


class CleanJsonl(unittest.TestCase):
    def test_only_clean_utf8_jsonl_is_read(self):
        good = '{"kind":"a","text":"caf\u00e9"}\n{"kind":"b"}\n'.encode("utf-8")
        bad = [b"\xef\xbb\xbf" + good, good.replace(b"\n", b"\r\n"), good[:-1],
               good.decode("utf-8").encode("cp1252"), b'{"kind":"a","t":"\x1b[31m"}\n',
               b'{"kind":"a","t":"\\u001b[31m"}\n', b'{"t":1}\n', b'[1]\n', b'{"kind":"a"}\n\n', b""]
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "results.jsonl"
            path.write_bytes(good)
            self.assertEqual(asm.read_clean_jsonl(folder)[0]["text"], "caf\u00e9")
            for data in bad:
                path.write_bytes(data)
                self.assertRaises(gate.BadInput, asm.read_clean_jsonl, path)
            self.assertRaises(gate.BadInput, asm.read_clean_jsonl, path.with_name("missing"))

    def test_cli_writes_clean_output_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            base = pathlib.Path(folder)
            for i in range(2):
                row = dict(stop_row(i, 0, i), text="caf\u00e9")
                (base / f"r{i}.jsonl").write_bytes((json.dumps(row, ensure_ascii=False) + "\n").encode("utf-8"))
            args = ["combine", str(base / "all.jsonl"), str(base / "r0.jsonl"), str(base / "r1.jsonl")]
            self.assertEqual(asm.main(args), 0)
            self.assertEqual(len(asm.read_clean_jsonl(base / "all.jsonl")), 2)
            self.assertEqual(asm.main(args), 2)
            self.assertEqual(asm.main(["cells", str(base / "c.json"), "X=" + str(base / "r0.jsonl")]), 2)
            self.assertEqual(asm.main(["cells", str(base / "c.json"), "--exclude", "daemon,harness",
                                       "A=" + str(base / "r0.jsonl"), "B=" + str(base / "r1.jsonl")]), 0)
            self.assertEqual(len(eq.load_cells(base / "c.json")["ctx8192-t1/decodeCancel"][0]), 2)

    def test_harness_writer_and_openmp_record_are_wired(self):
        self.assertNotIn("Add-Content", HARNESS)
        self.assertIn("$line = ConvertTo-JsonLine $h; Add-JsonLine $jsonl $line.json", HARNESS)
        self.assertLess(HARNESS.index("$ompEnv = @(Get-OmpEnvironment)"),
                        HARNESS.index("$proc = Start-Process -FilePath"))
        self.assertIn('$ompPolicy = Get-OmpPolicyLine "$Out\\$tag.err"', HARNESS)
        self.assertIn("ompEnvironment = $ompEnv; ompPolicyLine = $ompPolicy", HARNESS)
        self.assertIn("kind = 'invocation'", HARNESS)

    def test_powershell_helpers(self):
        shell = shutil.which("powershell") or shutil.which("pwsh")
        if shell is None:
            self.skipTest("no PowerShell: Test-N7Receipt.ps1 NOT RUN")
        done = subprocess.run([shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                               "-File", str(HERE / "Test-N7Receipt.ps1")],
                              capture_output=True, text=True, timeout=180)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn("PASS model-free #184 receipt helpers", done.stdout)


if __name__ == "__main__":
    unittest.main()
