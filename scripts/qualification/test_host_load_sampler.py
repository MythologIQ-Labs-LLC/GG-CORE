"""Controls for the #184 external host-load sampler (synthetic, plus a model-free live read)."""
import json
import pathlib
import subprocess
import sys
import time
import unittest

import host_load_sampler as load
from test_n7_receipt import HARNESS, HERE, sample, snap


class HostLoad(unittest.TestCase):
    def test_external_load_excludes_only_the_named_roles(self):
        begin, end = sample(external=100)["begin"], sample(external=100)["end"]
        got = load.external_load(begin, end, ["daemon:a-ctx8192-t1", "harness"])
        self.assertEqual((got["totalTicks"], got["busyTicks"], got["excludedTicks"]), (1000, 400, 300))
        self.assertEqual(got["pct"], 10.0)
        self.assertEqual(load.external_load(begin, end, [])["pct"], 40.0)

    def test_process_registered_mid_interval_counts_whole_cpu(self):
        begin, end = snap(0, 0, 0, daemon=50), snap(600, 800, 200, daemon=350, observer=80)
        self.assertEqual(load.external_load(begin, end, ["daemon", "observer"])["excludedTicks"], 380)

    def test_unsupported_samples_give_no_figure(self):
        good = snap(600, 800, 200, daemon=350)
        cases = [(None, good, ()), (snap(0, 0, 0, daemon=400), good, ()),
                 (snap(0, 0, 0, daemon=None), good, ()), (snap(0, 0, 0), good, ("observer",)),
                 (snap(0, 0, 0), snap(0, 0, 0), ()), (snap(0, 0, 0), snap(900, 800, 0), ()),
                 ({"system": {"idleTicks": True}}, good, ()), (snap(0, 0, 0), {"system": good["system"]}, ())]
        for begin, end, require in cases:
            got = load.external_load(begin, end, ["daemon"], require)
            self.assertIsNone(got["pct"], got)
            self.assertTrue(got["reasons"])

    def test_negative_residue_is_reported_not_clamped(self):
        got = load.external_load(snap(0, 0, 0, daemon=0), snap(900, 950, 50, daemon=120), ["daemon"])
        self.assertEqual(got["pct"], -2.0)

    def test_commands_are_closed(self):
        self.assertEqual(load.parse_command(b"\xef\xbb\xbfadd daemon:a-ctx8192-t1 42\r\n"),
                         ("add", "daemon:a-ctx8192-t1", 42))
        self.assertEqual(load.parse_command(b"snap\n"), ("snap",))
        for bad in (b"add role\n", b"add ro le 1\n", b"add r -1\n", b"snap now\n", b"", b"add r 1 2\n"):
            self.assertIsNone(load.parse_command(bad))

    @unittest.skipUnless(sys.platform == "win32", "Windows process counters")
    def test_live_sampler_reads_an_exited_registered_process(self):
        child = subprocess.Popen([sys.executable, "-I", "-c", "import sys; sys.stdin.read()"],
                                 stdin=subprocess.PIPE)
        proc = subprocess.Popen([sys.executable, "-I", str(HERE / "host_load_sampler.py")],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        def ask(line):
            proc.stdin.write(line + b"\n")
            proc.stdin.flush()
            return json.loads(proc.stdout.readline())
        try:
            self.assertEqual(proc.stdout.readline().strip(), b"ready")
            self.assertEqual(ask(b"add observer %d" % child.pid)["added"], "observer")
            self.assertIn("error", ask(b"add observer %d" % child.pid))
            self.assertIn("error", ask(b"rm -rf"))
            begin = ask(b"snap")
            child.communicate(b"")
            time.sleep(0.2)  # system counters advance in scheduler ticks
            end = ask(b"snap")
        finally:
            child.kill()
            proc.stdin.close()
            self.assertEqual(proc.wait(10), 0)  # end of input stops the sampler
            proc.stdout.close()
        seen = {p["role"]: p for p in end["processes"]}
        self.assertFalse(seen["observer"]["alive"])
        self.assertTrue(load.natural(seen["observer"]["cpuTicks"]))
        self.assertEqual(load.external_load(begin, end, ["observer", "sampler"])["reasons"], [])

    def test_harness_records_raw_samples_around_each_row(self):
        observe = HARNESS[HARNESS.index("function Observe("):HARNESS.index("# Stage every daemon first")]
        self.assertLess(observe.index("$begin = Read-HostLoadSnapshot"), observe.index("$row = & $work"))
        self.assertLess(observe.index("$row = & $work"), observe.index("$end = Read-HostLoadSnapshot"))
        self.assertIn('Add-HostLoadTarget "daemon:$tag" $proc.Id', HARNESS)
        self.assertIn("Add-HostLoadTarget 'observer' $p.Id",
                      (HERE / "n7_stop_observer.ps1").read_text(encoding="utf-8"))
        self.assertEqual(HARNESS.count("Rec (Observe {"), 6)


if __name__ == "__main__":
    unittest.main()
