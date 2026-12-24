import contextlib
import io
from pathlib import Path
from types import SimpleNamespace
import unittest

import n7_d2_screen as d


def row(kind="decodeCancel"):
    return dict(kind=kind, ack=True, ackMs=10, terminalMs=20, quiesced=True,
                postTerminalRead="TIMEOUT", samples=2, sampleStartMs=20,
                cpuObservationStartMs=20, confirmedQuietMs=220, tailWallMs=20,
                cpuIntervals=[dict(intervalMs=100, cpuMs=0), dict(intervalMs=100, cpuMs=2)])


class D2(unittest.TestCase):
    def rolling(self, ticks):
        return dict(row(), sampler="rolling-v2", sampleStartUs=20000,
                    requestedIntervalMs=10, confirmedQuietMs=21 + 11*len(ticks),
                    samples=len(ticks), cpuIntervals=[dict(us=11000, cpuTicks=t) for t in ticks])

    def test_busy_then_two_disjoint_confirmations(self):
        r = self.rolling([200000, 200000] + [0]*20)
        self.assertEqual(d.observe(r)[0], 263)
        # Two overlapping 110 ms spans must not suffice.
        with self.assertRaises(ValueError):
            d.observe(self.rolling([0]*19))

    def test_cpu_is_accumulated_over_each_whole_window(self):
        for k in (0, 10):
            r = self.rolling([0]*20)
            for i in range(k, k+10):
                r["cpuIntervals"][i]["cpuTicks"] = 15000
            with self.assertRaises(ValueError):
                d.observe(r)
            r["cpuIntervals"][k]["cpuTicks"] -= 1
            self.assertEqual(d.observe(r)[0], 241)

    def test_malformed_rolling_receipts(self):
        for fields in (dict(confirmedQuietMs=201), dict(samples=True),
                       dict(sampleStartUs=0), dict(sampler="unknown")):
            with self.assertRaises(ValueError):
                d.observe(dict(self.rolling([0]*20), **fields))
        for fields in (dict(cpuTicks=True), dict(cpuTicks=-1), dict(us=0)):
            r = self.rolling([0]*20)
            r["cpuIntervals"][0].update(fields)
            with self.assertRaises(ValueError):
                d.observe(r)

    def test_short_pilot_reports_resolution_without_pass(self):
        args = SimpleNamespace(labels=["on"], contexts=["8192", "16384"], threads=["0"], reps=1)
        sample = dict(self.rolling([156250] + [0]*20), rep=0, tag="on-ctx8192-t0")
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertFalse(d.screen([sample], args))
        self.assertIn("min positive CPU ticks 156250", output.getvalue())
        self.assertIn("observed max ms 252", output.getvalue())
        with self.assertRaisesRegex(ValueError, "mixed"):
            d.screen([sample, row()], args)

    def test_confirmed_not_last_busy(self):
        self.assertEqual(d.observe(row())[0], 220)

    def test_invalid(self):
        for fields in [dict(confirmedQuietMs=20), dict(ackMs=True), dict(terminalMs=30),
                       dict(postTerminalRead="LATE_BYTES"), dict(quiesced=False),
                       dict(sampleStartMs=float("nan")), dict(samples=1), dict(ack=False)]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                d.observe({**row(), **fields})
        for value in [15, -1, float("inf"), True]:
            bad = row()
            bad["cpuIntervals"][0]["cpuMs"] = value
            with self.assertRaises(ValueError):
                d.observe(bad)

    def test_deadline_counts_terminal_lag(self):
        sample = dict(row("prefillDeadline"), timeoutMs=2000, answeredAfterMs=2900,
                      deadlineToQuietUpperMs=1120)
        self.assertEqual(d.observe(sample)[0], 1120)
        sample["deadlineToQuietUpperMs"] = 220
        with self.assertRaises(ValueError):
            d.observe(sample)

    def test_anchors_and_phase(self):
        s = dict(incomplete=False, phase="prefill", anchor="answer_legacy", s4_unix_ms=300)
        r = dict(kind="prefillDeadline", stages=s, tailClockOriginUnixMs=100, confirmedQuietMs=200)
        self.assertFalse(d.trace_ok(r))
        s["anchor"] = "daemon_deadline"
        self.assertTrue(d.trace_ok(r))
        s["s4_unix_ms"] = 301
        self.assertFalse(d.trace_ok(r))
        s["s4_unix_ms"] = 300
        s["phase"] = "decode"
        self.assertFalse(d.trace_ok(r))

    def test_exact_limits(self):
        for limits in d.LIMITS.values():
            p, m = limits
            self.assertTrue(d.within([p]*29 + [m], limits)[2])
            self.assertFalse(d.within([p]*28 + [p+1, m], limits)[2])
            self.assertFalse(d.within([p]*29 + [m+1], limits)[2])
            with self.assertRaises(ValueError):
                d.within([p]*29, limits)

    def test_no_pooling(self):
        args = SimpleNamespace(labels=["x"], contexts=["8192", "16384"], threads=["1", "2"], reps=30)
        rows = [dict(row(k), rep=i, tag=f"x-ctx{c}-t{t}", timeoutMs=2000,
                     answeredAfterMs=2010, deadlineToQuietUpperMs=230)
                for k in (*d.LIMITS, "queuedCancel") for c in args.contexts
                for t in args.threads for i in range(30)]
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(d.screen(rows, args))
            self.assertFalse(d.screen(rows[:-1], args))
            with self.assertRaises(ValueError):
                d.screen(rows + rows[:1], args)
            for r in rows[:2]:
                r["deadlineToQuietUpperMs"] = 1100
                r["confirmedQuietMs"] = 1100
                r["cpuIntervals"][1]["intervalMs"] = 980
            self.assertFalse(d.screen(rows, args))

    def test_harness_contract(self):
        script = Path(__file__).with_name("n7_packaged_stop_tail.ps1").read_text()
        # #184: the stagger follows the combined repetition index (-RepOffset, default 0).
        self.assertEqual(script.count("500 * ($rep % 3)"), 3)
        self.assertIn("$rep = $RepOffset + $r", script)
        self.assertEqual(script.count("$reply = Read-StopFrames "), 3)
        self.assertEqual(script.count(".postTerminalRead = Probe-Late-Bytes"), 4)
        for field in ("cpuIntervals", "sampleStartUs", "confirmedQuietMs",
                      "deadlineToQuietUpperMs", "ackMs", "terminalMs"):
            self.assertIn(field + " =", script)
