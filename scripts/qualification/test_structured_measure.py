"""Negative controls for the structured memory and stop-latency measurement (no model)."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import journey_cli as cli
import structured_measure as measure
from process_memory import Sampler

MIB = 1024 * 1024


def line(message, **fields):
    return json.dumps({"fields": dict(fields, message=message), "target": "gg_core::stop"})


def events(cancels=measure.CANCELS, deadlines=measure.DEADLINES, **change):
    seen = [{"phase": "decode", "done": 40, "dropped": 0} for _ in range(cancels + deadlines)]
    released = [{"cancel_flag": True, "deadline_passed": False, "run_ms": 1004, "dropped": 0}
                for _ in range(cancels)]
    released += [{"cancel_flag": False, "deadline_passed": True, "run_ms": 1504, "dropped": 0}
                 for _ in range(deadlines)]
    for (kind, index), fields in change.get("edits", {}).items():
        {"observed": seen, "released": released}[kind][index].update(fields)
    return {"observed": seen, "released": released}


class FakePipe:
    def __init__(self, frames):
        self.frames, self.sent = list(frames), []

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    def auth(self, env, feature):
        self.feature = feature

    def send(self, doc):
        self.sent.append(doc)

    def recv(self, timeout=0):
        return self.frames.pop(0)

    def quiet(self):
        self.quieted = True


def complete(ident, document=measure.DOCUMENT, tokens=500):
    return {"type": "structured_inference_response", "request_id": ident,
            "outcome": {"status": "complete", "json": json.dumps(document),
                        "tokens_generated": tokens}}


def stopped(ident, code):
    return {"type": "structured_inference_response", "request_id": ident,
            "outcome": {"status": "refused", "error_code": code, "error": "x"}}


class Trace(unittest.TestCase):
    def test_complete_trace_passes_and_the_schema_admits_one_document(self):
        self.assertEqual(measure.check_trace(events())["released"][0]["run_ms"], 1004)
        properties = measure.SCHEMA["properties"]
        self.assertEqual({k: v["enum"] for k, v in properties.items()},
                         {k: [v] for k, v in measure.DOCUMENT.items()})
        self.assertEqual(measure.SCHEMA["required"], list(measure.DOCUMENT))

    def test_missing_or_extra_events_fail(self):
        for cancels, deadlines in ((9, 5), (10, 4), (11, 5)):
            with self.assertRaisesRegex(cli.JourneyError, "stop-trace-count"):
                measure.check_trace(events(cancels, deadlines))
        short = events()
        short["observed"].pop()
        with self.assertRaisesRegex(cli.JourneyError, "stop-trace-count"):
            measure.check_trace(short)

    def test_a_stop_outside_decode_or_before_the_worker_ran_fails(self):
        cases = {("observed", 0): {"phase": "prefill"}, ("observed", 3): {"done": 0},
                 ("observed", 12): {"dropped": 1}}
        for key, fields in cases.items():
            with self.assertRaisesRegex(cli.JourneyError, "stop-not-in-decode"):
                measure.check_trace(events(edits={key: fields}))
        for key, fields in {("released", 0): {"run_ms": 899}, ("released", 10): {"run_ms": 1349},
                            ("released", 2): {"run_ms": None}, ("released", 4): {"dropped": 2}}.items():
            with self.assertRaisesRegex(cli.JourneyError, "stop-not-active"):
                measure.check_trace(events(edits={key: fields}))

    def test_a_stop_with_the_wrong_cause_fails(self):
        cases = {("released", 0): {"cancel_flag": False}, ("released", 1): {"deadline_passed": True},
                 ("released", 10): {"deadline_passed": False}}
        for key, fields in cases.items():
            with self.assertRaisesRegex(cli.JourneyError, "stop-trace-cause"):
                measure.check_trace(events(edits={key: fields}))
        measure.check_trace(events(edits={("released", 11): {"cancel_flag": True}}))

    def test_trace_reader_keeps_order_and_refuses_a_broken_line(self):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "daemon.log"
        text = ["Stop-stage trace: enabled (gg_core::stop JSON lines on stderr)",
                line(measure.OBSERVED, phase="decode", done=7, dropped=0), "plain text",
                line(measure.RELEASE, cancel_flag=True, run_ms=1001, dropped=0),
                line("another stop event", run_ms=1)]
        path.write_text("\n".join(text), encoding="utf-8")
        found = measure.trace(path)
        self.assertEqual(found["observed"], [{"phase": "decode", "done": 7, "dropped": 0}])
        self.assertEqual(found["released"], [{"cancel_flag": True, "run_ms": 1001, "dropped": 0}])
        path.write_text('{"target":"gg_core::stop" broken', encoding="utf-8")
        with self.assertRaisesRegex(cli.JourneyError, "stop-trace-line"):
            measure.trace(path)


class Exchange(unittest.TestCase):
    def stop(self, frames, cancel):
        pipe = FakePipe(frames)
        with patch.object(measure, "Pipe", lambda env: pipe), patch.object(measure.time, "sleep"):
            return measure.stop_once({}, "m", 7, cancel), pipe

    def test_cancel_accepts_either_frame_order_and_requires_recovery(self):
        ack = {"type": "cancel_response", "request_id": 7, "cancelled": True}
        for frames in ([ack, stopped(7, "cancelled")], [stopped(7, "cancelled"), ack]):
            latency, pipe = self.stop(frames + [complete(1007)], True)
            self.assertGreaterEqual(latency, 0)
            self.assertEqual([m["type"] for m in pipe.sent][1], "cancel_request")
            self.assertTrue(pipe.quieted)

    def test_cancel_refuses_a_finished_request_a_bad_ack_or_a_failed_recovery(self):
        ack = {"type": "cancel_response", "request_id": 7, "cancelled": True}
        late = dict(ack, cancelled=False)
        cases = (([ack, complete(7)], "refusal-envelope|refusal-code"),
                 ([late, stopped(7, "cancelled")], "cancel-ack"),
                 ([stopped(7, "cancelled"), stopped(7, "cancelled")], "stop-frames"),
                 ([ack, stopped(7, "deadline_exceeded")], "refusal-code"),
                 ([ack, stopped(7, "cancelled"), stopped(1007, "cancelled")], "structured-not-complete"))
        for frames, code in cases:
            with self.assertRaisesRegex(cli.JourneyError, code):
                self.stop(frames + [complete(1007)] * (len(frames) == 2), True)

    def test_deadline_needs_the_deadline_refusal(self):
        self.stop([stopped(7, "deadline_exceeded"), complete(1007)], False)
        for frame in (stopped(7, "cancelled"), complete(7)):
            with self.assertRaises(cli.JourneyError):
                self.stop([frame, complete(1007)], False)

    def test_complete_requires_the_exact_document(self):
        self.assertEqual(measure.completed(complete(3), 3), 500)
        wrong = dict(measure.DOCUMENT, **{"field-00": "x"})
        twice = complete(3)
        twice["outcome"]["json"] = '{"a":1,"a":2}'
        for reply, ident in ((complete(3, wrong), 3), (complete(3), 4), (complete(3, tokens=0), 3),
                             (twice, 3), (stopped(3, "cancelled"), 3)):
            with self.assertRaises(cli.JourneyError):
                measure.completed(reply, ident)


class Memory(unittest.TestCase):
    def test_verdict_needs_every_part_and_reviews_an_exceeded_allowance(self):
        full = {"memory": {"within_allowance": True}, "cancel": {}, "deadline": {}, "stop_trace": {}}
        self.assertEqual(measure.verdict(full), "PASS")
        self.assertEqual(measure.verdict(dict(full, memory={"within_allowance": False})), "REVIEW")
        for missing in full:
            self.assertEqual(measure.verdict({k: v for k, v in full.items() if k != missing}), "FAIL")

    def test_memory_delta_is_the_sampled_peak_above_warm_idle(self):
        values = iter([100, 130, 110, 110 + 65, 120])
        read = lambda: {"private": next(values) * MIB, "working_set": MIB, "peak_commit": MIB}  # noqa: E731
        frames = [complete(i) for i in range(1, 2 + measure.MEMORY_RUNS)]

        class Once(Sampler):
            def _loop(self):
                self.peak, self.count = self.read(), 1

        with patch.object(measure, "Pipe", lambda env: FakePipe(frames)), \
                patch.object(measure, "Sampler", Once), patch.object(measure.time, "sleep"):
            result = measure.measure_memory({}, "m", read)
        self.assertEqual(result["first_request_private_delta"], 30 * MIB)
        self.assertEqual(result["private_delta_bytes"], 65 * MIB)
        self.assertFalse(result["within_allowance"])

    def test_sampler_keeps_the_peak_and_fails_closed(self):
        values = iter([5, 9, 7] + [1] * 10000)
        with Sampler(lambda: {"private": next(values), "working_set": 1}, interval=0.001) as sampler:
            while sampler.count < 3:
                pass
        self.assertEqual(sampler.peak["private"], 9)

        def broken():
            raise OSError("gone")
        with self.assertRaisesRegex(cli.JourneyError, "memory-sampler"):
            with Sampler(broken):
                pass


if __name__ == "__main__":
    unittest.main()
