"""Controls for the #184 R3 stop CPU observer and its ABBA comparison (synthetic)."""
import json
import os
import tempfile
import unittest

import stop_cpu_equivalence as eq
import stop_cpu_observer as ob

F = 10_000_000  # QPC ticks per second in these fixtures


def read(target, offset_ms=0.0, span_ms=0.1, cpu=0, alive=True):
    before = target + round(offset_ms * F / 1000)
    return {"targetQpc": target, "beforeQpc": before, "afterQpc": before + round(span_ms * F / 1000),
            "cpuTicks": cpu, "targetAlive": alive}


def obs(cpu, quantum=156250):
    o = ob.observation(read(0, cpu=1000), read(3_000_000, cpu=1000 + cpu), F, quantum)
    return dict(o, sendBeforeQpc=0, sendAfterQpc=100, counterSamplesTicks=[i * (quantum or 0) for i in range(4)])


def block(a1, b1, b2, a2, load=(2, 2, 2, 2)):
    return [{"label": l, "observer": obs(c), "hostLoadPct": h}
            for l, c, h in zip("ABBA", (a1, b1, b2, a2), load)]


class Observer(unittest.TestCase):
    def test_summary_cannot_override_raw_evidence(self):
        for patch in (dict(begin=None), dict(end=read(3_000_000, offset_ms=3)),
                      dict(cpuTicks=-1), dict(cpuTicks=1), dict(sendAfterQpc=21000),
                      dict(sendBeforeQpc=None), dict(counterSamplesTicks=None),
                      dict(counterSamplesTicks=[1, 2]), dict(counterSamplesTicks=[5, 4])):
            bad = block(0, 0, 0, 0)
            bad[0]["observer"].update(patch)
            self.assertEqual(eq.compare_cell([bad]*5)["verdict"], "REVIEW")
        bad[0] = dict(block(0, 0, 0, 0)[0], hostLoadPct=True)
        self.assertEqual(eq.compare_cell([bad]*5)["verdict"], "REVIEW")

    def test_comparison_requires_live_target_at_both_reads(self):
        for endpoint in ("begin", "end"):
            for flag in (False, None, 1):
                blocks = [block(0, 0, 0, 0) for _ in range(5)]
                raw = blocks[-1][0]["observer"][endpoint]
                if flag is None:
                    del raw["targetAlive"]
                else:
                    raw["targetAlive"] = flag
                self.assertEqual(eq.compare_cell(blocks)["verdict"], "REVIEW")

    def test_fixed_window_inside_tolerance(self):
        o = obs(50_000)
        self.assertTrue(o["valid"])
        self.assertEqual(o["cpuTicks"], 50_000)
        self.assertEqual(o["classification"], "DIAGNOSTIC_FIXED_WINDOW")

    def test_endpoint_offsets_spans_and_regressions_are_invalid(self):
        cases = [(read(0, offset_ms=2.1), read(3_000_000)),
                 (read(0), read(3_000_000, offset_ms=-2.1)),
                 (read(0, span_ms=2.5), read(3_000_000)),
                 (read(0), read(3_000_000, span_ms=-0.1)),
                 (read(0), read(3_100_000)),
                 (read(0, cpu=10), read(3_000_000, cpu=9)),
                 (read(0, cpu=None), read(3_000_000))]
        for begin, end in cases:
            with self.subTest(begin=begin, end=end):
                o = ob.observation(begin, end, F, 156250)
                self.assertFalse(o["valid"])
                self.assertIsNone(o["cpuTicks"], "no interpolation or partial value")
                self.assertEqual(o["classification"], "INVALID")

    def test_target_exit_invalidates_either_read(self):
        for begin, end in ((read(0, alive=False), read(3_000_000)),
                           (read(0), read(3_000_000, alive=False)),
                           (read(0, alive=None), read(3_000_000))):
            o = ob.observation(begin, end, F, 156250)
            self.assertFalse(o["valid"])
            self.assertIsNone(o["cpuTicks"])

    def test_target_line_digits_with_optional_bom(self):
        for raw, want in ((b"123\n", 123), (b"123\r\n", 123), (b"\xef\xbb\xbf123\n", 123),
                          (b"\xef\xbb\xbf\xef\xbb\xbf1\n", None), (b"\n", None), (b"", None),
                          (b"-5\n", None), (b" 5\n", None), (b"5x\n", None), (b"1" * 20 + b"\n", None),
                          (b"\xef\xbb\xbf\n", None)):
            with self.subTest(raw=raw):
                self.assertEqual(ob.parse_target(raw), want)

    def test_cells_file_with_optional_bom(self):
        cells = {"cell": [block(0, 0, 0, 0)]}
        text = json.dumps(cells).encode("utf-8")
        bom = b"\xef\xbb\xbf"
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "cells.json")
            for raw, ok in ((text, True), (bom + text, True), (bom + bom + text, False),
                            (json.dumps(cells).encode("utf-16"), False)):
                with self.subTest(raw=raw[:8]):
                    with open(path, "wb") as handle:
                        handle.write(raw)
                    if ok:
                        self.assertEqual(eq.load_cells(path), cells)
                    else:
                        self.assertRaises(ValueError, eq.load_cells, path)

    def test_exactly_two_ms_is_accepted(self):
        self.assertTrue(ob.observation(read(0, offset_ms=2.0, span_ms=2.0),
                                       read(3_000_000, offset_ms=-2.0), F, 1)["valid"])


class Comparison(unittest.TestCase):
    def test_five_complete_blocks_within_one_quantum(self):
        r = eq.compare_cell([block(100_000, 50_000, 40_000, 90_000)] * 5)
        self.assertEqual(r["verdict"], "EQUIVALENT_DIAGNOSTIC")
        self.assertEqual(r["thresholdTicks"], 156250)
        r = eq.compare_cell([block(400_000, 50_000, 40_000, 390_000)] * 5)
        self.assertEqual(r["verdict"], "DIFFERENT_DIAGNOSTIC")

    def test_quantum_is_capped_and_must_be_measured(self):
        blocks = [[dict(e, observer=obs(0, quantum=200_000)) for e in block(0, 0, 0, 0)]] * 5
        self.assertEqual(eq.compare_cell(blocks)["thresholdTicks"], 156250)
        for q in (None, 0):
            blocks = [[dict(e, observer=obs(0, quantum=q)) for e in block(0, 0, 0, 0)]] * 5
            self.assertEqual(eq.compare_cell(blocks)["verdict"], "REVIEW")
        mixed = [block(0, 0, 0, 0)] * 4 + [[dict(e, observer=obs(0, quantum=100_000))
                                            for e in block(0, 0, 0, 0)]]
        self.assertEqual(eq.compare_cell(mixed)["verdict"], "REVIEW")

    def test_review_for_missing_invalid_or_loaded_blocks(self):
        good = block(0, 0, 0, 0)
        invalid = list(good)
        invalid[2] = dict(invalid[2], observer=ob.observation(read(0, offset_ms=3), read(3_000_000), F, 156250))
        cases = {"four blocks": [good] * 4,
                 "invalid kept": [good] * 5 + [invalid],
                 "load over 10%": [good] * 4 + [block(0, 0, 0, 0, load=(11, 9, 9, 9))],
                 "pair delta": [good] * 4 + [block(0, 0, 0, 0, load=(0, 6, 2, 2))],
                 "load missing": [good] * 4 + [block(0, 0, 0, 0, load=(None, 1, 1, 1))],
                 "wrong order": [good] * 4 + [[good[1], good[0], good[2], good[3]]]}
        for name, blocks in cases.items():
            with self.subTest(name):
                r = eq.compare_cell(blocks)
                self.assertEqual(r["verdict"], "REVIEW")
                self.assertNotIn("medianPairedDiffTicks", r)


if __name__ == "__main__":
    unittest.main()
