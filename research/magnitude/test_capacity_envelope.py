"""Synthetic controls for the route-capacity boundary; no device claims."""
import unittest

from capacity_envelope import envelope
from expert_replay import Step
from test_native_trace_replay import fixture, raw
import native_trace_replay as n


def steps(*choices):
    return [Step(t, 0, tuple((0, e) for e in row)) for t, row in enumerate(choices)]


class TestEnvelope(unittest.TestCase):
    def test_exact_boundary_does_not_assert_native_fit(self):
        r = envelope({(0, 0): 4}, steps([0]), 4, 6, 0)
        self.assertEqual(r["verdict"], "NO_PAYLOAD_BOUND_VIOLATION_OBSERVED")
        self.assertEqual(r["native_fit"], "NOT_VERIFIED")
        self.assertEqual(r["largest_observed_full_route_bytes"], 4)

    def test_one_oversized_expert_disqualifies_whole_path(self):
        r = envelope({(0, 0): 9}, steps([0], [0]), 8, 16, 0)
        self.assertEqual(r["verdict"], "OBSERVED_WHOLE_EXPERT_EXCEEDS_TOTAL")
        self.assertEqual(r["per_tier_violations"]["gpu"]["route_rows_exceed_total_single"], 2)
        self.assertEqual(r["per_tier_violations"]["host"]["route_rows_exceed_total_single"], 0)

    def test_host_not_pooled_with_gpu(self):
        r = envelope({(0, 0): 8}, steps([0]), 32, 7, 0)
        self.assertEqual(r["verdict"], "OBSERVED_WHOLE_EXPERT_EXCEEDS_TOTAL")
        self.assertEqual(r["per_tier_violations"]["host"]["route_rows_exceed_total_single"], 1)

    def test_reservation_leaves_insufficient_demand_capacity(self):
        r = envelope({(0, 0): 5}, steps([0]), 8, 16, 4)
        self.assertEqual(r["verdict"], "DEMAND_REQUIRES_RESERVE_RECLAIM_OR_DIFFERENT_EXECUTION")
        self.assertEqual(r["tier_unreserved_expert_bytes"], {"gpu": 4, "host": 12})
        self.assertEqual(r["per_tier_violations"]["gpu"]["route_rows_exceed_total_single"], 0)

    def test_topk_single_fit_is_not_full_set_fit(self):
        r = envelope({(0, 0): 5, (0, 1): 4}, steps([0, 1]), 8, 12, 0)
        self.assertEqual(r["verdict"], "FULL_ROUTE_REQUIRES_SERIALIZATION_OR_MORE_CAPACITY")
        self.assertEqual(r["largest_observed_expert_bytes"], 5)
        self.assertEqual(r["largest_observed_full_route_bytes"], 9)
        self.assertEqual(r["per_tier_violations"]["gpu"]["route_rows_exceed_unreserved_full_set"], 1)

    def test_unobserved_oversized_expert_not_hidden_by_trace(self):
        r = envelope({(0, 0): 4, (0, 1): 99}, steps([0]), 8, 16, 0)
        self.assertEqual(r["verdict"], "UNOBSERVED_INVENTORY_NOT_FULLY_COVERED")
        self.assertEqual(r["largest_declared_expert_bytes"], 99)
        self.assertEqual(r["largest_observed_expert_bytes"], 4)

    def test_unobserved_expert_exceeds_only_reserved_budget(self):
        r = envelope({(0, 0): 2, (0, 1): 7}, steps([0]), 8, 16, 4)
        self.assertEqual(r["verdict"], "INVENTORY_REQUIRES_RESERVE_RECLAIM_OR_DIFFERENT_EXECUTION")

    def test_policy_receipt_cannot_hide_impossible_fit(self):
        doc = fixture()
        data = raw(doc)
        r = n.evaluate(data, n.digest(data), 3, 8, 0, 2)
        self.assertEqual(r["capacity_envelopes"]["demand_only"]["verdict"],
                         "OBSERVED_WHOLE_EXPERT_EXCEEDS_TOTAL")
        self.assertEqual(r["capacity_envelopes"]["speculative_reserved"]["native_fit"], "NOT_VERIFIED")
        self.assertEqual(r["policies"]["static"]["capacity_envelope"], "demand_only")
        self.assertEqual(r["policies"]["lru_ssd_guarded"]["capacity_envelope"], "speculative_reserved")
        self.assertEqual(len({v["route_sha256"] for v in r["policies"].values()}), 1)
        self.assertIn("native_fit", r["not_proven"])

    def test_full_reserve_not_zero_cost(self):
        r = envelope({(0, 0): 1}, steps([0]), 8, 8, 8)
        self.assertEqual(r["tier_unreserved_expert_bytes"], {"gpu": 0, "host": 0})
        self.assertEqual(r["verdict"], "DEMAND_REQUIRES_RESERVE_RECLAIM_OR_DIFFERENT_EXECUTION")

    def test_reject_invalid_envelope_arguments(self):
        for gpu, host, reserve in ((0, 1, 0), (2, 1, 2), (1, 1, -1)):
            with self.subTest(gpu=gpu, host=host, reserve=reserve), self.assertRaises(ValueError):
                envelope({(0, 0): 1}, steps([0]), gpu, host, reserve)
