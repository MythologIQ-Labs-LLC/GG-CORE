"""Malformed status snapshots in the poll log never count as switches and never abort a summary (#137)."""
import unittest

import adaptive_native_report as adaptive

GOOD = {"at_unix_ms": 1000, "to_tier": "high", "outcome": "loaded_unverified"}
MALFORMED = [
    "not-a-dict",
    {"status": "text"},
    {"status": {"last_switch": "text"}},
    {"status": {"last_switch": {"to_tier": "high"}}},
    {"status": {"last_switch": {"at_unix_ms": "1000"}}},
    {"status": {"last_switch": {"at_unix_ms": True}}},
]


class MalformedStatus(unittest.TestCase):
    def test_malformed_snapshots_are_not_switches(self):
        self.assertEqual(adaptive.switches(MALFORMED), [])

    def test_valid_switch_survives_beside_malformed_ones(self):
        events = MALFORMED + [{"status": {"last_switch": GOOD}}, {"status": {"last_switch": GOOD}}]
        self.assertEqual(adaptive.switches(events), [GOOD])

    def test_reclamation_series_accepts_filtered_switches(self):
        seen = adaptive.switches(MALFORMED + [{"status": {"last_switch": GOOD}}])
        rows = [{"t_ms": t, "private_bytes": 1 << 20} for t in range(0, 4000, 100)]
        self.assertEqual(len(adaptive.series(rows, seen)), 1)

    def test_every_malformed_shape_is_reported(self):
        for event in MALFORMED:
            self.assertFalse(adaptive.last_switch(event)[0], event)

    def test_poll_gap_and_switchless_status_are_wellformed(self):
        for event in ({"status": None}, {"status": {}}, {"status": {"last_switch": None}},
                      {"status": {"last_switch": GOOD}}):
            self.assertTrue(adaptive.last_switch(event)[0], event)


if __name__ == "__main__":
    unittest.main()
