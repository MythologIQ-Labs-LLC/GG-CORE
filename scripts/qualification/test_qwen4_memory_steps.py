import unittest
from qwen4_memory_steps import analyze


def report():
    rows = [dict(cycle=i, requests_completed=5, loaded=dict(private_mib=4560),
                 unloaded=dict(private_mib=u)) for i, u in enumerate([1080, 1080, 1150, 1151], 1)]
    return dict(stage="complete", verdict="REVIEW", planned_cycles=4,
                requests_per_cycle=5, cycles=rows)


class MemorySteps(unittest.TestCase):
    def test_flat_next_load(self):
        out = analyze(report(), None)
        self.assertEqual(out["source_verdict"], "REVIEW")
        step = out["changes"][0]
        self.assertEqual((step["cycle"], step["unloaded_delta_mib"]), (3, 70))
        self.assertEqual(step["next_loaded_delta_mib"], 0)
        self.assertEqual(step["prior_reload_increment_mib"] - step["next_reload_increment_mib"], 70)
        self.assertIsNone(step["cleanup_overlap"])

    def test_next_load_also_rises(self):
        data = report()
        data["cycles"][3]["loaded"]["private_mib"] += 70
        step = analyze(data, [4])["changes"][0]
        self.assertTrue(step["cleanup_overlap"])
        self.assertEqual(step["next_loaded_delta_mib"], 70)

    def test_no_invented_final_reload(self):
        final = analyze(report(), [1])["changes"][1]
        self.assertEqual(final["cycle"], 4)
        self.assertIsNone(final["next_loaded_delta_mib"])
        self.assertFalse(final["cleanup_overlap"])

    def test_refuse_partial(self):
        for key, value in (("stage", "load"), ("planned_cycles", 5), ("verdict", "FAIL")):
            with self.assertRaises(ValueError):
                analyze(dict(report(), **{key: value}), None)
        for key in ("cycle", "requests_completed"):
            data = report()
            data["cycles"][1][key] = 1
            with self.assertRaises(ValueError):
                analyze(data, None)
