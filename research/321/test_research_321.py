"""Model-free tests for the #321 research panel and paired report."""
import re
import unittest

import paired_report as pr
import panel


def run(case, arm, cache="cold", rep=0, text=None, **over):
    full = arm == "full"
    row = dict(case_sha256=case["case_sha256"], arm=arm, cache=cache, rep=rep,
               prompt_tokens=6000 if full else 120, completion_tokens=3,
               ttft_s=60.0 if full else 2.0, total_s=61.0 if full else 3.0,
               prefill_ms=59000.0 if full else 1500.0, peak_working_set_mib=7000,
               finish_reason="stop",
               output_text=str(case["expected"]) if text is None else text)
    return dict(row, **over)


def grid(cases, reps=1, **over):
    return [run(c, arm, cache, rep, **over) for c in cases for arm in pr.ARMS
            for cache in pr.CACHES for rep in range(reps)]


class PanelTests(unittest.TestCase):
    def setUp(self):
        self.panel = panel.build(12, 40)

    def test_deterministic_identity(self):
        self.assertEqual(panel.digest(self.panel), panel.digest(panel.build(12, 40)))
        self.assertNotEqual(panel.digest(self.panel), panel.digest(panel.build(12, 41)))

    def test_selected_is_subset_holding_the_answer(self):
        for case in self.panel["cases"]:
            full = case["arms"]["full"][0]["content"].split("\n")
            selected = case["arms"]["selected"][0]["content"].split("\n")
            self.assertEqual(len([s for s in full if s.startswith("Record ")]), 40)
            records = [s for s in selected if s.startswith("Record ")]
            self.assertEqual(len(records), 3)
            self.assertTrue(set(selected) <= set(full))
            target = [s for s in records if s.startswith(f"Record {case['target_record']}:")]
            self.assertIn(f" shipped {case['expected']} crates ", target[0])

    def test_answer_is_unique_in_the_full_ledger(self):
        for case in self.panel["cases"]:
            text = case["arms"]["full"][0]["content"]
            ask = re.search(r"crates of (.+) did (\w+) ship to (\w+)\?", text).groups()
            hits = re.findall(rf"{ask[1]} shipped (\d+) crates of {ask[0]} to {ask[2]}\.", text)
            self.assertEqual(hits, [str(case["expected"])])

    def test_rejects_degenerate_requests(self):
        for cases, records in ((0, 40), (4, 3), (True, 40), (4, "40")):
            with self.assertRaises(ValueError):
                panel.build(cases, records)


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.panel = panel.build(6, 20)
        self.cases = self.panel["cases"]

    def test_answer_extraction(self):
        for text, want in (("42", 42), ("1,204", 1204), ("It was 1,204 crates.", None), ("none", None),
                           (None, None), ("12 or 13", None)):
            self.assertEqual(pr.answer(text), want)

    def test_exact_binomial(self):
        self.assertIsNone(pr.two_sided_binomial(0, 0))
        self.assertEqual(pr.two_sided_binomial(0, 5), 0.0625)
        self.assertEqual(pr.two_sided_binomial(3, 6), 1.0)
        # Discordant counts published by the cited study (8 versus 3): p = 0.2265625.
        self.assertEqual(pr.two_sided_binomial(3, 11), 0.2265625)

    def test_complete_grid(self):
        out = pr.report(self.panel, grid(self.cases, reps=2), 2)
        self.assertTrue(out["complete"])
        cold = out["full_vs_selected"]["cold"]
        self.assertEqual(cold["prompt_tokens"]["median_full_minus_selected"], 5880)
        self.assertEqual(cold["ttft_s"]["full_larger"], 6)
        self.assertEqual(cold["ttft_s"]["sign_test_p"], 0.03125)
        self.assertEqual(cold["accuracy"], dict(both=6, only_full=0, only_selected=0,
                                                neither=0, unmatched_cases=0, exact_p=None))

    def test_missing_and_failed_requests_are_retained(self):
        rows = grid(self.cases)
        rows.pop()
        rows[0] = dict(rows[0], finish_reason="error", output_text=None,
                       **{key: None for key in pr.METRICS})
        out = pr.report(self.panel, rows, 1)
        self.assertFalse(out["complete"])
        self.assertEqual(out["cells"]["selected/warm"]["missing"], 1)
        self.assertEqual(out["cells"]["full/cold"]["errors"], 1)
        self.assertEqual(out["cells"]["full/cold"]["correct_cases"], 5)
        self.assertEqual(out["full_vs_selected"]["cold"]["ttft_s"]["pairs"], 5)

    def test_wrong_and_unstable_answers(self):
        rows = grid(self.cases, reps=2)
        first = self.cases[0]["case_sha256"]
        for row in rows:
            wrong_full = row["case_sha256"] == first and row["arm"] == "full"
            flaky = row["case_sha256"] == self.cases[1]["case_sha256"] and row["rep"] == 1
            if wrong_full or (flaky and row["arm"] == "selected"):
                row["output_text"] = "0"
        out = pr.report(self.panel, rows, 2)
        self.assertEqual(out["full_vs_selected"]["cold"]["accuracy"]["only_selected"], 1)
        self.assertEqual(out["full_vs_selected"]["cold"]["accuracy"]["only_full"], 1)
        self.assertEqual(out["cells"]["selected/cold"]["unstable_cases"], 1)

    def test_partial_or_failed_reply_never_correct(self):
        rows = grid(self.cases)
        rows[0]["finish_reason"] = "error"
        rows[1]["finish_reason"] = "length"
        out = pr.report(self.panel, rows, 1)
        self.assertEqual(out["cells"]["full/cold"]["correct_cases"], 5)
        self.assertEqual(out["cells"]["full/warm"]["correct_cases"], 5)

    def test_disjoint_repetitions_never_paired(self):
        rows = grid(self.cases, reps=2)
        case = self.cases[0]["case_sha256"]
        for row in rows:
            if row["case_sha256"] == case and row["cache"] == "cold":
                if (row["rep"] == 0 and row["arm"] == "full") or (row["rep"] == 1 and row["arm"] == "selected"):
                    row["finish_reason"] = "error"
        out = pr.report(self.panel, rows, 2)["full_vs_selected"]["cold"]["ttft_s"]
        self.assertEqual(out["pairs"], 5)
        self.assertEqual(out["matched_repetitions"], 10)
        self.assertEqual(out["unmatched_repetitions"], 2)

    def test_unsupported_native_metrics_remain_null(self):
        rows = grid(self.cases, prefill_ms=None)
        out = pr.report(self.panel, rows, 1)
        self.assertIsNone(out["cells"]["full/cold"]["median_prefill_ms"])
        self.assertEqual(out["full_vs_selected"]["cold"]["prefill_ms"]["pairs"], 0)

    def test_rejects_invalid_rows(self):
        good = grid(self.cases)
        bad = (dict(good[0], arm="other"), dict(good[0], rep=1), dict(good[0], ttft_s=-1),
               dict(good[0], prompt_tokens=1.5), dict(good[0], extra=1),
               dict(good[0], case_sha256="f" * 64), dict(good[0], total_s=float("nan")))
        for row in bad:
            with self.assertRaises(ValueError):
                pr.report(self.panel, [row, *good[1:]], 1)
        with self.assertRaises(ValueError):
            pr.report(self.panel, good + good[:1], 1)
        with self.assertRaises(ValueError):
            pr.report({"cases": []}, good, 1)


if __name__ == "__main__":
    unittest.main()
