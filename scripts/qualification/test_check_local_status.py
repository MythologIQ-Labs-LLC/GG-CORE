import subprocess
import unittest
from unittest.mock import patch

import check_local_status as local


class LocalStatusTests(unittest.TestCase):
    def setUp(self):
        self.r = dict(memory_rss_bytes=1000, cpu_utilization_percent=0,
                      process_rss_available=True, process_cpu_available=True,
                      admission_slots_used=0, admission_slots_limit=2)
        self.data = dict(resources=self.r, models=[dict(state="ready")])

    def test_two_reads_allow_idle_zero(self):
        with patch.object(local, "read_status", side_effect=[{}, self.data]) as read, \
                patch.object(local.time, "sleep") as sleep:
            self.assertIn("0/2", local.main("cli"))
            self.assertEqual(read.call_count, 2)
            sleep.assert_called_once_with(0.5)

    def test_bad_metrics_and_busy_daemon_fail(self):
        for key, value in [("process_cpu_available", False), ("admission_slots_used", 1),
                           ("admission_slots_used", False), ("memory_rss_bytes", 0),
                           ("cpu_utilization_percent", float("nan")), ("admission_slots_limit", 0)]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                local.check(dict(self.data, resources=dict(self.r, **{key: value})))
        with self.assertRaises(ValueError):
            local.check(dict(self.data, models=[]))

    def test_malformed_response(self):
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"[]")):
            with self.assertRaises(ValueError):
                local.read_status("cli")
