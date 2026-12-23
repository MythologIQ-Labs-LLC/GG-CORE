"""Collector-side GPU prerequisites: layers parameter, VRAM sampler, tokens and CPU time (#50, #137).

Nothing here starts nvidia-smi, a daemon or a model: every probe is faked."""
import json
import os
import subprocess
import sys
import threading
import time
import unittest

import adaptive_native_lib as lib
import d6_sampling as sampling


class Layers(unittest.TestCase):
    def test_default_is_cpu_and_a_count_is_accepted(self):
        self.assertEqual(sampling.gpu_layers({}), 0)
        self.assertEqual(sampling.gpu_layers({sampling.LAYERS_VAR: "35"}), 35)
        self.assertEqual(sampling.gpu_layers({sampling.LAYERS_VAR: "2147483647"}), 2147483647)

    def test_anything_else_is_refused(self):
        for raw in ("-1", "1.5", "", "all", " 3", "2147483648", "\u0663"):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                sampling.gpu_layers({sampling.LAYERS_VAR: raw})

    def test_daemon_receives_the_count(self):
        self.assertEqual(lib.daemon_env("t", 1 << 30)["GG_CORE_N_GPU_LAYERS"], "0")
        self.assertEqual(lib.daemon_env("t", 1 << 30, 35)["GG_CORE_N_GPU_LAYERS"], "35")

    def test_cpu_protocol_text_is_unchanged_and_gpu_text_names_the_count(self):
        self.assertEqual(sampling.protocol(40, 0), "2x40 unary prompts verbatim, temperature 0, "
                         "max_tokens 16, GG_CORE_MAX_CONCURRENT=1, CPU")
        self.assertTrue(sampling.protocol(40, 35).endswith("GG_CORE_N_GPU_LAYERS=35"))
        self.assertNotEqual(sampling.protocol(40, 35), sampling.protocol(40, 36))


def smi(text, code=0):
    return lambda args: (code, text)


class Vram(unittest.TestCase):
    def test_listed_process_is_a_number(self):
        got = sampling.vram_sample(4321, smi("1111, 900\n4321, 1536\n"))
        self.assertEqual((got["available"], got["used_mib"], got["reason"]), (True, 1536, None))
        self.assertIs(type(got["t_ms"]), int)

    def test_rows_for_one_process_on_several_devices_are_summed(self):
        self.assertEqual(sampling.vram_sample(7, smi("7, 100\n7, 250\n"))["used_mib"], 350)

    def test_a_reported_zero_is_kept_as_a_measurement(self):
        got = sampling.vram_sample(7, smi("7, 0\n"))
        self.assertEqual((got["available"], got["used_mib"]), (True, 0))

    def test_no_number_is_unavailable_never_zero(self):
        def missing(args):
            raise FileNotFoundError("nvidia-smi")

        def slow(args):
            raise subprocess.TimeoutExpired(args, 5)

        cases = [(smi("7, [N/A]\n"), "memory_not_reported"), (smi("7, 100\n7, [N/A]\n"), "memory_not_reported"),
                 (smi("8, 100\n"), "process_not_listed"), (smi(""), "process_not_listed"),
                 (smi("7, 100\n", 9), "nvidia_smi_failed"), (smi("No devices were found\n"), "unparseable"),
                 (smi("7, 100, extra\n"), "unparseable"), (smi("7, -5\n"), "memory_not_reported"),
                 (missing, "nvidia_smi_not_run"), (slow, "nvidia_smi_not_run")]
        for run, reason in cases:
            with self.subTest(reason=reason):
                got = sampling.vram_sample(7, run)
                self.assertEqual((got["available"], got["used_mib"], got["reason"]), (False, None, reason))

    def test_query_is_per_process(self):
        seen = []
        sampling.vram_sample(7, lambda args: seen.append(args) or (0, "7, 1\n"))
        self.assertEqual(seen, [["nvidia-smi", "--query-compute-apps=pid,used_memory",
                                 "--format=csv,noheader,nounits"]])

    def test_poller_records_every_sample_and_survives_a_fault(self):
        halt, calls = threading.Event(), []

        def sample(pid):
            calls.append(pid)
            if len(calls) == 2:
                raise RuntimeError("fault")
            if len(calls) == 3:
                halt.set()
            return {"t_ms": len(calls), "available": True, "used_mib": 10, "reason": None}

        poller = sampling.start_vram(99, halt, 20, sample)
        poller.interval = 0.001
        receipt = sampling.vram_receipt(poller)
        self.assertEqual(calls, [99, 99, 99])
        self.assertEqual([s["available"] for s in receipt["samples"]], [True, False, True])
        self.assertEqual(receipt["samples"][1]["reason"], "sampler_error")
        self.assertEqual((receipt["status"], receipt["pid"]), ("sampled", 99))

    def test_cpu_run_is_recorded_as_not_sampled(self):
        self.assertIsNone(sampling.start_vram(99, threading.Event(), 0, self.fail))
        self.assertEqual(sampling.vram_receipt(None),
                         {"status": "not_sampled", "reason": "n_gpu_layers=0", "samples": []})


def lines(*text, then=""):
    """A stand-in for the PowerShell counter stream."""
    body = "import sys,time\n" + "".join(f"print({x!r},flush=True)\n" for x in text) + then
    return lambda pid: [sys.executable, "-c", body]


class Counter(unittest.TestCase):
    def sampler(self, *text, then="", timeout=20):
        got = sampling.CounterSampler(7, lines(*text, then=then), timeout)
        self.addCleanup(got.close)
        return got

    def test_values_and_gaps(self):
        got = self.sampler("1,3298820096", "0,0", "error", "N/A", "2,0")
        rows = [got(7) for _ in range(6)]
        self.assertEqual([(r["used_mib"], r["reason"]) for r in rows],
                         [(3146, None), (None, "process_not_listed"), (None, "counter_read_failed"),
                          (None, "unparseable"), (0, None), (None, "counter_stopped")])
        self.assertEqual([r["available"] for r in rows], [True, False, False, False, True, False])
        self.assertEqual(got(7)["reason"], "counter_stopped")

    def test_a_reading_keeps_its_arrival_time(self):
        got = self.sampler("1,1048576", then="time.sleep(60)")
        while got.lines.empty():
            time.sleep(0.01)
        arrived = int(time.time() * 1000)
        time.sleep(0.3)
        self.assertLessEqual(got(7)["t_ms"], arrived)

    def test_a_silent_or_missing_counter_is_a_recorded_gap(self):
        self.assertEqual(self.sampler(then="time.sleep(60)", timeout=0.05)(7)["reason"], "counter_timeout")
        missing = sampling.CounterSampler(7, lambda pid: ["no-such-program-gg"])
        self.assertEqual(missing(7)["reason"], "counter_not_run")
        missing.close()

    def test_poller_stops_the_counter_process_and_names_it(self):
        halt, got = threading.Event(), self.sampler("1,2097152", then="time.sleep(60)", timeout=0.2)
        poller = sampling.start_vram(7, halt, 99, got)
        while not poller.samples:
            time.sleep(0.01)
        halt.set()
        receipt = sampling.vram_receipt(poller)
        self.assertEqual(receipt["samples"][0]["used_mib"], 2)
        self.assertIn("GPU Process Memory", receipt["query"])
        self.assertIsNotNone(got.proc.poll())

    def test_the_command_filters_on_the_process(self):
        command = sampling.counter_command(4321)
        self.assertIn("'pid_4321_*'", command[-1])
        self.assertIn("'\\GPU Process Memory(*)\\Dedicated Usage'", command[-1])


class FakeDaemon:
    def __init__(self, reply, clock, exit_code=0):
        self.reply, self.clock, self.exit_code = reply, iter(clock), exit_code

    def cpu_ms(self):
        return next(self.clock)

    def cli(self, *args):
        return {"exit": self.exit_code, "ms": 250, "out": json.dumps(self.reply), "err": "refused"}


class Usage(unittest.TestCase):
    def infer(self, reply, clock=(1000, 1800), exit_code=0):
        return lib.infer(FakeDaemon(reply, clock, exit_code), "low", "qwen2.5", "prompt", 16)

    def test_tokens_and_daemon_cpu_time_are_captured(self):
        got = self.infer({"output": "12", "tokens_generated": 2, "prompt_tokens": 31, "completion_tokens": 2})
        self.assertEqual(got["tokens"], {"prompt": 31, "completion": 2, "generated": 2})
        self.assertEqual((got["daemon_cpu_ms"], got["ok"], got["ms"], got["output"]), (800, True, 250, "12"))

    def test_absent_usage_and_unreadable_clock_stay_null(self):
        got = self.infer({"output": "12", "tokens_generated": 2}, clock=(None, 1800))
        self.assertEqual(got["tokens"], {"prompt": None, "completion": None, "generated": 2})
        self.assertIsNone(got["daemon_cpu_ms"])
        for clock in ((1000, None), (1800, 1000), (1.5, 2.5), (True, True)):
            self.assertIsNone(self.infer({"output": "x", "tokens_generated": 1}, clock)["daemon_cpu_ms"], clock)
        bad = self.infer({"output": "x", "tokens_generated": -1, "prompt_tokens": "3", "completion_tokens": True})
        self.assertEqual(bad["tokens"], {"prompt": None, "completion": None, "generated": None})

    def test_failed_request_has_no_usage(self):
        got = self.infer({"output": "x", "tokens_generated": 9}, exit_code=1)
        self.assertEqual((got["ok"], got["tokens"]), (False, {"prompt": None, "completion": None, "generated": None}))

    def test_flood_rows_keep_tokens_and_cpu_time(self):
        import adaptive_native

        class Poller:
            def latest(self):
                return {"current_tier": "high"}

        daemon = FakeDaemon({"output": "h", "tokens_generated": 4, "completion_tokens": 4}, iter(int, 1))
        log, tiers = [], [{"id": "low", "template": "a"}, {"id": "high", "template": "b"}]
        adaptive_native.flood(daemon, Poller(), tiers, {"low": "l", "high": "h"}, 0.05, log)
        self.assertTrue(log)
        for row in log:
            self.assertEqual(row["tokens"]["completion"], 4)
            self.assertEqual((row["daemon_cpu_ms"], row["served_by_requested"]), (0, True))

    def test_process_cpu_clock(self):
        if os.name != "nt":
            self.assertIsNone(sampling.process_cpu_ms(os.getpid()))
            return
        first = sampling.process_cpu_ms(os.getpid())
        self.assertIs(type(first), int)
        sum(i * i for i in range(400000))
        self.assertGreaterEqual(sampling.process_cpu_ms(os.getpid()), first)
        self.assertIsNone(sampling.process_cpu_ms(0x7FFFFFFC))
        daemon = lib.Daemon(".", "exe", {}, "t")
        self.assertIsNone(daemon.cpu_ms())


if __name__ == "__main__":
    unittest.main()
