"""Discriminating controls for the adaptive speculative-admission experiment."""
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from adaptive_spec_lab import (
    AdaptiveAdmission, CHALLENGES, WASTE_LIMIT, challenge_trace, execute, run_adaptive,
)
from native_trace_replay import digest
from packed_route_lab import CHUNK, SIZE, canonical, create_fixture

A, B, C, D = (0, 0), (0, 1), (3, 0), (3, 1)
INV = {k: 8 for k in (A, B, C, D)}


def admission(**overrides):
    opts = dict(chunk=4, resident=32, reserve=16, idle_steps=6, waste_limit=16)
    opts.update(overrides)
    return AdaptiveAdmission(INV, **opts)


def observe(p, layer, keys, excess=0):
    plan = p.admit(layer)
    p.settle(layer, keys, excess)
    return plan


class AdmissionTests(unittest.TestCase):
    def test_two_prior_completed_rows_required_per_layer(self):
        p = admission()
        self.assertEqual(observe(p, 0, (A, B)).keys, ())
        self.assertEqual(observe(p, 3, (C, D)).keys, ())
        self.assertEqual(observe(p, 0, (B, A)).keys, ())
        self.assertEqual(p.admit(0).keys, (B, A))
        p.settle(0, (A, B), 0)
        self.assertEqual(p.admit(3).keys, ())
        p.settle(3, (C, D), 0)
        self.assertEqual(p.admit(3).keys, (C, D))

    def test_intersection_excludes_previous_row_only_keys(self):
        p = admission()
        observe(p, 0, (A,))
        observe(p, 0, (A, B))
        self.assertEqual(p.admit(0).keys, (A,))

    def test_zero_and_exhausted_risk_disable_speculation(self):
        for limit in (0, 8):
            p = admission(waste_limit=limit)
            observe(p, 0, (A, B))
            observe(p, 0, (A, B))
            plan = p.admit(0)
            self.assertEqual(plan.risk_bytes, limit)
            p.settle(0, (B,), limit)
            observe(p, 0, (B,))
            self.assertEqual(p.admit(0).keys, ())
            self.assertEqual(p.waste_bytes, limit)

    def test_success_does_not_replenish_risk(self):
        p = admission(waste_limit=8)
        observe(p, 0, (A, B))
        observe(p, 0, (A, B))
        observe(p, 0, (A, B), 4)
        # Remaining four bytes cannot reserve the next eight-byte extent.
        self.assertEqual(observe(p, 0, (A, B), 0).keys, ())
        self.assertEqual(p.waste_bytes, 4)
        self.assertEqual(p.admit(0).keys, ())

    def test_exact_step_and_payload_bounds(self):
        # Eight-byte extent: two copies + digest/publish = three steps.
        for opts, expected in ((dict(idle_steps=2), ()),
                               (dict(idle_steps=3), (A,)),
                               (dict(resident=24), (A,)),
                               (dict(resident=23), ())):
            p = admission(**opts)
            observe(p, 0, (A, B)); observe(p, 0, (A, B))
            self.assertEqual(p.admit(0).keys, expected)

    def test_invalid_budget_and_unsettled_plan_refused(self):
        for opts in (dict(waste_limit=-1), dict(waste_limit=True),
                     dict(reserve=33), dict(idle_steps=513)):
            with self.assertRaises(ValueError):
                admission(**opts)
        p = admission()
        p.admit(0)
        with self.assertRaisesRegex(ValueError, "unsettled"):
            p.admit(3)
        with self.assertRaisesRegex(ValueError, "layer-mismatch"):
            p.settle(False, (A,), 0)
        with self.assertRaisesRegex(ValueError, "invalid-completed-row"):
            p.settle(0, (C,), 0)
        with self.assertRaisesRegex(ValueError, "waste-escrow-exceeded"):
            p.settle(0, (A,), 1)
        p.settle(0, (A,), 0)

    def test_measured_waste_cannot_exceed_escrow(self):
        p = admission(waste_limit=8)
        observe(p, 0, (A, B)); observe(p, 0, (A, B))
        self.assertEqual(p.admit(0).risk_bytes, 8)
        with self.assertRaisesRegex(ValueError, "waste-escrow-exceeded"):
            p.settle(0, (A,), 9)
        p.settle(0, (A,), 8)
        self.assertEqual(p.admit(0).risk_bytes, 0)


class ActualIOTests(unittest.TestCase):
    def fixture(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        m, t = create_fixture(root)
        return root, m, t

    def test_future_changed_route_cannot_change_prior_admission(self):
        root, m, t = self.fixture()
        first = CHALLENGES["stable-then-change"]
        changed = list(first)
        # Same completed prefix; new current/future route.
        changed[2] = ((2, 3), (0, 1))
        a, b = [run_adaptive(root, m, digest(m), raw, digest(raw)) for raw in
                (challenge_trace(t, first), challenge_trace(t, tuple(changed)))]
        # Position 2 / layer 0: previous two completed rows are identical.
        self.assertEqual(a["admission_ledger"][4]["admitted"], [[0, 0], [0, 1]])
        self.assertEqual(a["admission_ledger"][4]["admitted"], b["admission_ledger"][4]["admitted"])
        self.assertNotEqual(a["admission_ledger"][4]["charged_excess_bytes"],
                            b["admission_ledger"][4]["charged_excess_bytes"])

    def test_short_read_window_charges_partial_then_stops(self):
        root, m, t = self.fixture()
        raw = challenge_trace(t, CHALLENGES["stable-then-change"])
        actual = os.preadv
        calls = 0

        def short_first_spec(fd, buffers, offset):
            nonlocal calls
            calls += 1
            if calls == 33:  # First prefetch after four rows of demand-only reads.
                return actual(fd, [buffers[0][:len(buffers[0]) // 2]], offset)
            return actual(fd, buffers, offset)

        with patch("packed_transfer.os.preadv", side_effect=short_first_spec):
            result = run_adaptive(root, m, digest(m), raw, digest(raw),
                                  idle_steps=5, waste_limit=SIZE)
        self.assertEqual(result["admission_ledger"][4]["idle_work_steps"], 5)
        self.assertEqual(result["admission_ledger"][4]["charged_excess_bytes"], SIZE)
        self.assertEqual(result["transfer"]["bytes_discarded"], SIZE)
        self.assertEqual(result["waste_bytes"], SIZE)
        self.assertEqual(result["transfer"]["bytes_read"] - result["route_payload_bytes"], SIZE)
        self.assertTrue(all(not row["admitted"] for row in result["admission_ledger"][5:]))
        self.assertEqual(result["final_resident_reserved_stage"], [0, 0, 0])

    def test_failed_prefetch_not_hidden_by_demand_retry(self):
        root, m, t = self.fixture()
        raw = challenge_trace(t, CHALLENGES["stable-then-change"])
        actual = os.preadv
        calls = 0

        def fail_first_spec(fd, buffers, offset):
            nonlocal calls
            calls += 1
            return 0 if calls == 33 else actual(fd, buffers, offset)

        with patch("packed_transfer.os.preadv", side_effect=fail_first_spec):
            with self.assertRaisesRegex(ValueError, "speculation-transfer-failed"):
                run_adaptive(root, m, digest(m), raw, digest(raw))

    def test_actual_receipts_challenge_counts_and_exact_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = execute(Path(tmp))
        expected = {
            "original-mixed": ((120, 140, 130), (0, 16, 1), (0, 4, 2)),
            "disjoint-alternation": ((160, 300, 160), (0, 0, 0), (0, 28, 0)),
            "repeating-phase-shifts": ((160, 220, 170), (0, 16, 0), (0, 12, 2)),
            "stable-then-change": ((160, 180, 170), (0, 24, 8), (0, 4, 2)),
        }
        self.assertEqual(set(result["cases"]), set(expected))
        for name, case in result["cases"].items():
            work, hits, waste = expected[name]
            for trial in case["trials"]:
                by_policy = {r["policy"]: r for r in trial["runs"]}
                arms = [by_policy[p] for p in ("demand-only", "previous-row", "adaptive")]
                self.assertEqual(tuple(r["total_work_steps"] for r in arms), work)
                self.assertEqual(tuple(r["ready_hits"] for r in arms), hits)
                self.assertEqual(tuple(r["excess_read_bytes"] // SIZE for r in arms), waste)
                for r in arms:
                    self.assertEqual(r["consumer_sha256"], case["expected_consumer_sha256"])
                    self.assertEqual(r["read_bytes"], r["copied_bytes"])
                    self.assertEqual(r["final_resident_reserved_stage"], [0, 0, 0])
                    self.assertLessEqual(r["peak_stage_bytes"], CHUNK)
                self.assertLessEqual(arms[2]["excess_read_bytes"], WASTE_LIMIT)
                self.assertEqual(sum(row["charged_excess_bytes"] for row in case["adaptive_admission_ledger"]),
                                 arms[2]["excess_read_bytes"])
        self.assertEqual(result["native_performance"], "NOT_QUALIFIED")

    def test_pinned_trace_and_manifest_still_enforced(self):
        root, m, t = self.fixture()
        with self.assertRaises(ValueError):
            run_adaptive(root, m, "0"*64, t, digest(t))
        mod = json.loads(t)
        mod["fixture_sha256"] = "1"*64
        raw = canonical(mod)
        with self.assertRaisesRegex(ValueError, "fixture-pack-pin"):
            run_adaptive(root, m, digest(m), raw, digest(raw))


if __name__ == "__main__":
    unittest.main()
