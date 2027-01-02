"""Synthetic archive/collector boundary tests: no model, binary, GPU or native claims."""
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from cold_switch_recheck import LIMIT, screen


def reply(tier, prompt):
    return dict(ok=True, output=f"{tier}-{prompt}", error=None)


def failure():
    return dict(ok=False, output=None, error="recorded CLI error (cause not attested)")


def step(i, src, dst, phase="loaded_unverified", success=True):
    at = 10000 + i * 25000
    start = at * 1000000
    return dict(
        **{"from": src, "to": dst}, began_ms=at, completed_ms=at + 1000,
        client_started_ns=start, client_finished_ns=start + 1000000000, exit=0 if success else 1 if phase == "refused" else 5,
        fields=dict(phase=phase, operation_id=f"{i:064x}", ready="false"),
        in_flight=dict(reply(src, "long"), client_started_ns=start - 500000000,
                       client_finished_ns=start + 500000000),
        after={"to": reply(dst, "short") if success else failure(),
               "from": failure() if success else reply(src, "short")})


def fixture(gpu=True):
    switches = [step(i, *("low", "high") if i % 2 == 0 else ("high", "low")) for i in range(20)]
    drain = step(20, "low", "high", "refused", False)
    drain["low_after"] = reply("low", "short")
    drain["fields"]["detail"] = ("release wait expired with 1 in-flight request(s) still holding the source; "
                                  "the switch was refused and the source is still serving under its original handle "
                                  "(target not loaded); retry later or with a longer wait")
    drain["handle_before"], drain["handle_after"] = 51, [51, "ready"]
    failed = step(21, "low", "high", "rolled_back_unverified", False)
    for s in switches + [drain, failed]:
        s["status_after"] = dict(operation_id=s["fields"]["operation_id"], exit=s["exit"],
                                 fields={k: v for k, v in s["fields"].items() if k != "operation_id"})
    start = failed["began_ms"] + 25000
    end = start + 1000
    rows = [dict(t_ms=t, private_bytes=100 << 20, working_set_bytes=90 << 20,
                 job_found=True, job_limit_bytes=str(LIMIT), job_peak_bytes=str(200 << 20))
            for t in range(1000, end + 31000, 250)]
    raw = [dict(t_ms=t, available=True, used_mib=100 if t < end else 20, reason=None)
           for t in range(1000, end + 31000, 500)]
    models = dict(low="a"*64, high="b"*64)
    return dict(switches=switches, refs={tier: {p: f"{tier}-{p}" for p in ("short", "long")}
                                        for tier in ("low", "high")},
                round_trips=10, drain_refusal=drain, failed_target=failed,
                unload=dict(exit=0), unload_timing=dict(requested_ms=start, completed_ms=end),
                no_resident={t: failure() for t in ("low", "high")}, models=models, models_after=dict(models),
                stop=dict(exit=0), exe_sha256="c"*64, n_gpu_layers=1 if gpu else 0,
                vram=dict(status="sampled", pid=42, samples=raw) if gpu else dict(status="not_sampled", samples=[]),
                daemon_pid=42, limit_bytes=LIMIT, readiness_poller_finished=True,
                readiness=[dict(t_ms=1000, ready=True, models=[["low", "ready"]]),
                           dict(t_ms=end, ready=False, models=[])]), rows


class ArchiveTest(unittest.TestCase):
    def write(self, data, rows):
        (self.out / "cold-switch.json").write_text(json.dumps(data), encoding="utf-8")
        (self.out / "memory-switch.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.out = Path(self.temp.name)
        self.data, self.rows = fixture()

    def assert_review(self, key):
        self.write(self.data, self.rows)
        report = screen(self.out)
        self.assertEqual(report["screen"], "REVIEW", report)
        self.assertIs(report["checks"][key], False)

    def test_consistent_cpu_and_gpu_are_only_dev_runs(self):
        for mode in (False, True):
            with self.subTest(mode=mode):
                self.write(*fixture(mode))
                report = screen(self.out)
                self.assertEqual(report["screen"], "CONSISTENT", report["checks"])
                self.assertEqual(report["classification"], "DEV-RUN")
                self.assertIs(report["evidence_attested"], False)
                self.assertEqual(len(report["transitions"]), 21)
                for file, field in (("cold-switch.json", "receipt_sha256"), ("memory-switch.jsonl", "memory_sha256")):
                    self.assertEqual(report[field], sha256((self.out / file).read_bytes()).hexdigest())

    def test_flight_finished_before_switch(self):
        s = self.data["switches"][0]
        s["in_flight"]["client_finished_ns"] = s["client_started_ns"] - 1
        self.assert_review("client_overlap_observed")

    def test_wrong_prompt_fingerprint(self):
        self.data["switches"][0]["after"]["to"] = reply("high", "long")
        self.assert_review("target_short_attributed")

    def test_drain_error_cannot_be_successful_observation(self):
        self.data["drain_refusal"]["low_after"]["ok"] = False
        self.assert_review("drain_refused_source_observed")

    def test_refusal_is_not_arbitrary_phase(self):
        self.data["drain_refusal"]["fields"]["detail"] = "source missing"
        self.assert_review("drain_refused_source_observed")

    def test_status_mismatch(self):
        self.data["failed_target"]["status_after"]["fields"]["phase"] = "unknown"
        self.assert_review("post_probe_status_reconciled")

    def test_rollback_exact_exit(self):
        self.data["failed_target"]["exit"] = 1
        self.assert_review("rollback_source_observed")

    def test_false_success_exit(self):
        self.data["switches"][0]["exit"] = False
        self.assert_review("ordinary_switches")

    def test_missing_actual_error(self):
        self.data["no_resident"]["high"]["error"] = None
        self.assert_review("unloaded_both_requests_unsuccessful")

    def test_omitted_round_trip(self):
        del self.data["switches"][-2:]
        self.assert_review("ten_complete_round_trips")

    def test_duplicated_operation_id(self):
        self.data["switches"][1]["fields"]["operation_id"] = self.data["switches"][0]["fields"]["operation_id"]
        self.assert_review("distinct_operation_ids")

    def test_missing_readiness_lifecycle(self):
        del self.data["readiness_poller_finished"]
        self.assert_review("readiness_poll_events_recorded")

    def test_overlapping_windows(self):
        self.data["switches"][0]["completed_ms"] = self.data["switches"][1]["began_ms"]
        self.assert_review("ordered_operation_timing")

    def test_job_peak_regresses(self):
        self.rows[-2]["job_peak_bytes"] = "300000000"
        self.assert_review("job_limit_and_peak")

    def test_invalid_working_set(self):
        self.rows[0]["working_set_bytes"] = True
        self.assert_review("working_set_samples")

    def test_post_unload_gap(self):
        del self.rows[-100:]
        self.assert_review("post_unload_window_observed")

    def test_gpu_wrong_pid(self):
        self.data["vram"]["pid"] = 43
        self.assert_review("vram_mode_and_coverage")

    def test_gpu_duplicate_samples(self):
        self.data["vram"]["samples"].insert(2, deepcopy(self.data["vram"]["samples"][1]))
        self.assert_review("vram_mode_and_coverage")

    def test_gpu_missing_switch_bracket(self):
        at = self.data["switches"][0]["began_ms"]
        self.data["vram"]["samples"] = [r for r in self.data["vram"]["samples"] if not at - 5000 <= r["t_ms"] <= at + 3000]
        self.assert_review("vram_mode_and_coverage")

    def test_legacy_is_review(self):
        for key in ("unload_timing", "round_trips", "daemon_pid", "readiness_poller_finished"):
            del self.data[key]
        for s in self.data["switches"] + [self.data["drain_refusal"], self.data["failed_target"]]:
            for k in ("completed_ms", "client_started_ns", "client_finished_ns"):
                del s[k]
        self.assert_review("client_overlap_observed")

    def test_duplicate_receipt_field_is_invalid_cli_and_read_only(self):
        self.write(self.data, self.rows)
        path = self.out / "cold-switch.json"
        path.write_text('{"x":1,"x":2}', encoding="utf-8")
        before = path.read_bytes()
        command = [sys.executable, "-B", str(Path(__file__).with_name("cold_switch_recheck.py")), str(self.out)]
        proc = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(proc.returncode, 1)
        self.assertEqual(json.loads(proc.stdout)["screen"], "INVALID")
        self.assertEqual(path.read_bytes(), before)

    def test_duplicate_memory_timestamp_is_invalid(self):
        self.rows.insert(2, deepcopy(self.rows[1]))
        self.write(self.data, self.rows)
        with self.assertRaises(ValueError):
            screen(self.out)


if __name__ == "__main__":
    unittest.main()
