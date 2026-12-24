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
            self.assertEqual(pipe.sent[1], {"type": "cancel_request", "request_id": 7})
            self.assertEqual(pipe.sent[0]["parameters"]["timeout_ms"], 120000)
            self.assertEqual(pipe.feature, measure.FEATURE)
            self.assertTrue(pipe.quieted)
        other = dict(ack, request_id=8)
        with self.assertRaisesRegex(cli.JourneyError, "cancel-ack"):
            self.stop([other, stopped(7, "cancelled"), complete(1007)], True)

    def test_latency_is_timed_to_the_terminal_frame_and_past_the_deadline(self):
        ack = {"type": "cancel_response", "request_id": 7, "cancelled": True}
        frames = [stopped(7, "cancelled"), ack, complete(1007)]
        # clock reads: request sent, cancel sent, terminal read, acknowledgement read, recovery x2
        with patch.object(measure.time, "perf_counter", side_effect=[0, 1.0, 1.004, 1.5, 2, 3]):
            self.assertEqual(self.stop(frames, True)[0], 4.0)
        frames = [stopped(7, "deadline_exceeded"), complete(1007)]
        with patch.object(measure.time, "perf_counter", side_effect=[0, 1.512, 2, 3]):
            latency, pipe = self.stop(frames, False)
        self.assertEqual(latency, 12.0)
        self.assertEqual(pipe.sent[0]["parameters"]["timeout_ms"], measure.DEADLINE_MS)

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
        wide = {k: v["enum"][3] for k, v in measure.WIDE["properties"].items()}
        self.assertEqual(measure.completed(complete(3, wide), 3, measure.WIDE), 500)
        with self.assertRaises(cli.JourneyError):
            measure.completed(complete(3, wide), 3)
        short = {k: v for k, v in measure.DOCUMENT.items() if k != "field-01"}
        with self.assertRaises(cli.JourneyError):
            measure.completed(complete(3, short), 3)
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

    def memory(self, private, peak_commit, samples=100):
        values, peaks = iter(private), iter(peak_commit)
        read = lambda: {"private": next(values) * MIB, "working_set": MIB,  # noqa: E731
                        "peak_commit": next(peaks) * MIB}
        wide = {k: v["enum"][0] for k, v in measure.WIDE["properties"].items()}
        frames = [complete(i) for i in range(1, 2 + measure.MEMORY_RUNS)] + [complete(9, wide)]

        class Once(Sampler):
            def _loop(self):
                self.peak, self.count = self.read(), samples

        with patch.object(measure, "Pipe", lambda env: FakePipe(frames)), \
                patch.object(measure, "Sampler", Once), patch.object(measure.time, "sleep"):
            return measure.measure_memory({}, "m", read)

    def test_memory_verdict_uses_the_os_peak_above_loaded_idle(self):
        # reads: loaded idle, first-request sampler, warm idle, later-requests sampler, after
        result = self.memory([100, 130, 110, 140, 120], [100, 130, 130, 150, 164])
        self.assertEqual(result["os_peak_commit_above_loaded_bytes"], 64 * MIB)
        self.assertEqual(result["sampled_peak_above_loaded_bytes"], 40 * MIB)
        self.assertEqual(result["sampled_warm_peak_above_warm_idle_bytes"], 30 * MIB)
        self.assertTrue(result["within_allowance"])
        over = self.memory([100, 101, 101, 101, 101], [100, 101, 101, 101, 165])
        self.assertFalse(over["within_allowance"])
        with patch.object(measure.time, "perf_counter", side_effect=range(0, 1000, 10)):
            with self.assertRaisesRegex(cli.JourneyError, "memory-sample-density"):
                self.memory([100] * 5, [100] * 5, samples=1)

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


class Main(unittest.TestCase):
    def main(self, measure_fn, log_text=""):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        spec, log, seen = root / "spec.json", root / "daemon.log", {}
        spec.write_text(json.dumps({"source_commit": "0" * 40}), encoding="utf-8")
        log.write_text(log_text, encoding="utf-8")

        class FakeJourney:
            def __init__(self, binary, spec, stage, env):
                seen.update(spec=spec, stopped=False)

            identity = serve = lambda self: None

            def stop(self):
                seen["stopped"] = True

        argv = ["x", "--spec", str(spec), "--receipt", str(root / "r.json"), "--daemon-log", str(log)]
        names = {"verify_spec": lambda *a: "bin", "runtime_receipt": lambda *a: {},
                 "input_record": lambda s: {}, "Journey": FakeJourney, "measure": measure_fn,
                 "trace": lambda path: seen.setdefault("traced", {}),
                 "check_trace": lambda *a: seen.setdefault("checked", a)}
        with patch.multiple(measure, **names), patch("sys.argv", argv):
            code = measure.main()
        return code, json.loads((root / "r.json").read_text(encoding="utf-8")), seen

    @staticmethod
    def filled(within):
        def fill(journey, receipt):
            receipt.update(memory={"within_allowance": within, "first_request": {"tokens": 9}},
                           cancel={}, deadline={})
        return fill

    def test_pass_needs_the_trace_check_and_review_or_error_exit_nonzero(self):
        code, receipt, seen = self.main(self.filled(True))
        self.assertEqual((code, receipt["status"]), (0, "PASS"))
        self.assertEqual(seen["spec"]["daemon_env"], {"GG_CORE_STOP_TRACE": "1"})
        self.assertEqual(seen["checked"][1:4], (measure.CANCELS, measure.DEADLINES, 9))
        self.assertTrue(seen["stopped"])
        code, receipt, _ = self.main(self.filled(False))
        self.assertEqual((code, receipt["status"]), (1, "REVIEW"))

        def broken(journey, receipt):
            self.filled(True)(journey, receipt)
            raise cli.JourneyError("structured-document")
        code, receipt, seen = self.main(broken)
        self.assertEqual((code, receipt["status"], receipt["error"]), (1, "FAIL", "structured-document"))
        self.assertTrue(seen["stopped"])
        self.assertNotIn("checked", seen)

    def test_a_daemon_log_with_earlier_content_is_refused(self):
        code, receipt, seen = self.main(self.filled(True), log_text="old run\n")
        self.assertEqual((code, receipt["error"]), (1, "daemon-log-not-fresh"))
        self.assertNotIn("spec", seen)


if __name__ == "__main__":
    unittest.main()
