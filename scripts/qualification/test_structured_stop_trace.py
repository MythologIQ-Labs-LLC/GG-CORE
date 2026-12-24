"""Negative controls for the stop-trace reader used by measurement gates (no model)."""
import json
import tempfile
import unittest
from pathlib import Path

import journey_cli as cli
import structured_stop_trace as stop

FLOOR = {True: 900, False: 1350}


def line(message, span=None, **fields):
    event = {"fields": dict(fields, message=message), "target": "gg_core::stop"}
    return json.dumps(dict(event, span={"queue_id": span, "name": "stop_scope"}) if span else event)


def events(cancels=10, deadlines=5, edits=None):
    total = cancels + deadlines
    seen = [{"phase": "decode", "done": 40, "dropped": 0, "last_decode_ms": 15.5,
             "queue_id": 5 + 2 * i} for i in range(total)]
    released = [{"cancel_flag": True, "deadline_passed": i >= cancels, "dropped": 0,
                 "run_ms": 1504 if i >= cancels else 1004, "queue_id": 5 + 2 * i}
                for i in range(total)]
    for (kind, index), fields in (edits or {}).items():
        {"observed": seen, "released": released}[kind][index].update(fields)
    return {"observed": seen, "released": released}


class Check(unittest.TestCase):
    def check(self, found, cancels=10, deadlines=5, tokens=500):
        return stop.check_trace(found, cancels, deadlines, tokens, FLOOR)

    def refused(self, code, edits):
        for key, fields in edits.items():
            with self.assertRaisesRegex(cli.JourneyError, code, msg=str((key, fields))):
                self.check(events(edits={key: fields}))

    def test_complete_trace_passes_with_or_without_the_flag_on_a_deadline(self):
        self.assertEqual(len(self.check(events())["released"]), 15)
        self.check(events(edits={("released", 11): {"cancel_flag": False}}))

    def test_missing_or_extra_events_fail(self):
        for cancels, deadlines in ((9, 5), (10, 4), (11, 5)):
            with self.assertRaisesRegex(cli.JourneyError, "stop-trace-count"):
                self.check(events(cancels, deadlines))
        for kind in ("observed", "released"):
            short = events()
            short[kind].pop()
            with self.assertRaisesRegex(cli.JourneyError, "stop-trace-count"):
                self.check(short)

    def test_events_of_different_requests_do_not_pair(self):
        self.refused("stop-trace-pairing", {("observed", 2): {"queue_id": 99},
                                            ("released", 2): {"queue_id": None},
                                            ("observed", 3): {"queue_id": None}})

    def test_a_stop_outside_decode_or_after_the_last_token_fails(self):
        self.refused("stop-not-in-decode", {
            ("observed", 0): {"phase": "prefill"}, ("observed", 3): {"done": 0},
            ("observed", 4): {"done": 500}, ("observed", 12): {"dropped": 1},
            ("observed", 5): {"last_decode_ms": None}, ("observed", 6): {"done": 3.0}})

    def test_a_stop_before_the_worker_ran_fails(self):
        self.refused("stop-not-active", {
            ("released", 0): {"run_ms": 899}, ("released", 10): {"run_ms": 1349},
            ("released", 2): {"run_ms": None}, ("released", 4): {"dropped": 2}})

    def test_a_stop_with_the_wrong_cause_fails(self):
        self.refused("stop-trace-cause", {
            ("released", 0): {"cancel_flag": False}, ("released", 1): {"deadline_passed": True},
            ("released", 10): {"deadline_passed": False}})


class Read(unittest.TestCase):
    def log(self, lines):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "daemon.log"
        path.write_text("\n".join(lines), encoding="utf-8")
        return path

    def test_reader_keeps_order_takes_the_span_id_and_ignores_other_lines(self):
        found = stop.trace(self.log([
            "Stop-stage trace: enabled (gg_core::stop JSON lines on stderr)",
            line(stop.OBSERVED, span=7, phase="decode", done=7, dropped=0, text="x"),
            json.dumps({"fields": {"message": stop.RELEASE}, "target": "other"}), "plain text",
            line(stop.RELEASE, cancel_flag=True, run_ms=1001, dropped=0, queue_id=7),
            line("another stop event", run_ms=1)]))
        self.assertEqual(found["observed"],
                         [{"phase": "decode", "done": 7, "dropped": 0, "queue_id": 7}])
        self.assertEqual(found["released"],
                         [{"cancel_flag": True, "run_ms": 1001, "dropped": 0, "queue_id": 7}])

    def test_reader_refuses_a_broken_line_and_non_scalar_fields(self):
        for bad in ('{"target":"gg_core::stop" broken', line(stop.RELEASE, run_ms="1001"),
                    line(stop.RELEASE, run_ms=[1]), json.dumps({"target": "gg_core::stop"})):
            with self.assertRaisesRegex(cli.JourneyError, "stop-trace-line"):
                stop.trace(self.log([bad]))


if __name__ == "__main__":
    unittest.main()
