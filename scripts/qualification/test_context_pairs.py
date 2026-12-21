import unittest

from context_pairs import STATES, check, unique


class PanelTests(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(case_sha256="a"*64, profile_sha256="b"*64, arm=a, cache=c,
                          prompt_tokens=7680 if a == "full" else 100,
                          context=8192, output_budget=512) for a, c in STATES]

    def test_exact_fit(self):
        self.assertTrue(check(self.rows, ["a" * 64])["eligible"])

    def test_wholly_absent_case(self):
        result = check(self.rows, ["a" * 64, "d" * 64])
        self.assertFalse(result["eligible"])
        self.assertEqual(result["blocked_cases_by_reason"]["missing"], 1)

    def test_retain_blocked_cases(self):
        for reason, rows in [
            ("missing", self.rows[:-1]),
            ("overflow", [dict(r, prompt_tokens=7681) for r in self.rows]),
            ("uncounted", [dict(r, prompt_tokens=None) for r in self.rows]),
            ("cache_mismatch", [dict(self.rows[0], prompt_tokens=99), *self.rows[1:]]),
        ]:
            with self.subTest(reason=reason):
                report = check(self.rows + [dict(r, case_sha256="c"*64) for r in rows], ["a" * 64, "c" * 64])
                self.assertFalse(report["eligible"])
                self.assertEqual(report["cases"], 2)
                self.assertEqual(report["blocked_cases_by_reason"][reason], 1)

    def test_reject_invalid_inputs(self):
        for change in (dict(prompt_tokens=True), dict(context=4096), dict(output_budget=1),
                       dict(profile_sha256="e"*64), dict(prompt="private"), dict(cache="other")):
            with self.assertRaises(ValueError):
                check([dict(self.rows[0], **change), *self.rows[1:]], ["a" * 64])
        for panel in ([], self.rows * 2):
            with self.assertRaises(ValueError):
                check(panel, ["a" * 64])
        with self.assertRaises(ValueError):
            unique([("a", 1), ("a", 2)])
