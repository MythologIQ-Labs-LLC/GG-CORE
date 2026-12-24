import unittest
from gguf_phase_delta import delta


class PhaseTests(unittest.TestCase):
    def setUp(self):
        self.c = dict(prefill_kv_samples_total=2, prefill_kv_span_total=100,
                      prefill_context_positions_total=512, prefill_tokens_total=80,
                      prefix_reused_tokens_total=20, prefill_ns_total=3000000)
        self.after = dict(uptime_secs=1, gguf_phase_totals=self.c)

    def test_two_prompts_no_commit(self):
        r = delta({"uptime_secs": 0}, self.after)
        self.assertEqual(r["mean_kv_span_positions"], 50)
        self.assertEqual(r["reused_tokens"], 20)
        self.assertEqual(r["prefill_host_ms"], 3)
        self.assertEqual(r["decode_commits"], 0)

    def test_commit_difference(self):
        self.c.update(decode_commits_total=6, decode_ns_total=3000000)
        prior = {key: 0 for key in self.c}
        prior.update(decode_commits_total=2, decode_ns_total=1000000)
        r = delta(dict(uptime_secs=1, gguf_phase_totals=prior), self.after)
        self.assertEqual((r["decode_commits"], r["decode_host_ms"]), (4, 2))

    def test_hybrid_model_without_kv_samples(self):
        self.c.update(prefill_kv_samples_total=0, prefill_kv_span_total=0,
                      prefill_context_positions_total=0)
        r = delta({"uptime_secs": 0}, self.after)
        self.assertIsNone(r["mean_kv_span_positions"])
        self.assertEqual(r["prefill_tokens"], 80)
        for key in ("prefill_kv_samples_total", "prefill_kv_span_total",
                    "prefill_context_positions_total"):
            del self.c[key]
        self.assertIsNone(delta({"uptime_secs": 0}, self.after)["mean_context_positions"])
        with self.assertRaises(ValueError):
            delta({"uptime_secs": 0}, dict(uptime_secs=1, gguf_phase_totals={
                **self.c, "prefill_kv_samples_total": 1}))

    def test_bad_samples(self):
        for bad in (dict(prefill_kv_samples_total=0), dict(prefill_kv_span_total=513),
                    dict(decode_commits_total=True), dict(decode_commits_total=1)):
            with self.assertRaises(ValueError):
                delta({"uptime_secs": 0}, dict(uptime_secs=1, gguf_phase_totals={**self.c, **bad}))
        with self.assertRaises(ValueError):
            delta(dict(uptime_secs=1, gguf_phase_totals=dict(self.c, prefill_tokens_total=100)), self.after)
