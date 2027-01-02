"""Model-free campaign prerequisites and negative controls, not Windows acceptance."""
import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import n7_campaign_gate as c
import n7_stop_stage_report as gate
from test_n7_d2_screen import row as quiet_row
from test_stop_cpu_observer import obs
from test_n7_stop_stage_report import stop_events

HERE = Path(__file__).resolve().parent
ENV = [{"name": "OMP_WAIT_POLICY", "state": "set", "value": "PASSIVE"}]
FILES = [{"path": name, "sha256": "a" * 64, "size": 123}
         for name in ("gg-core-cli.exe", "gg_core.dll", "msvcp140.dll",
                      "vcomp140.dll", "vcruntime140.dll", "vcruntime140_1.dll")]
MANIFEST = json.dumps(dict(schema="gg-core-offline-package/v1", name="GG-CORE",
                            target="windows-x86_64", commit="b"*40, files=FILES)).encode()
PIN = hashlib.sha256(MANIFEST).hexdigest()


def run(label="newoff", ident=1, offset=0, reps=30, contexts=c.CONTEXTS, threads=c.THREADS):
    ident = f"{ident:032x}"
    rows = [dict(kind="invocation", invocationId=ident, repOffset=offset, reps=reps, collectHostLoad=True,
                 ompEnvironment=copy.deepcopy(ENV), campaignPlan=dict(schema="n7-v1-campaign-v1",
                     warmupKind="prefillCancel", warmupCount=1, warmupAfterMs=1500, idlePhysicalHostAttested=True,
                     externalCpuDefinition="all-except-measured-daemon", contexts=list(contexts), threads=list(threads),
                     collectStopCpuObserver=True)),
            dict(kind="identity", label=label, custody="pinned-installed-package", manifest_sha256=PIN,
                 producer="b"*40, exe_sha256="a"*64, model_sha256=gate.APPROVED_MODEL_SHA,
                 runtime_files=copy.deepcopy(FILES), trace_enabled=label=="newon")]
    ix, rid, tick, warmed = 0, offset * 1000000, 10, False
    for ctx in contexts:
        for t in threads:
            tag = f"{label}-ctx{ctx}-t{t}"
            rows.append(dict(kind="daemon", tag=tag, invocationId=ident, ready=True,
                             ompEnvironment=copy.deepcopy(ENV), ompPolicyLine=dict(policy="passive", origin="inherited")))
            dx = 0

            def measurement(kind, rep):
                nonlocal ix, dx, rid, tick
                out = dict(kind=kind, tag=tag, invocationId=ident, rep=rep, invocationRep=rep-offset)
                if kind in c.CANCELS + ("warmupCancel", "prefillDeadline"):
                    out["requestId"] = rid
                    rid += 1
                if kind in c.CANCELS + ("warmupCancel",):
                    out.update(cancelIndexInvocation=ix, cancelIndexDaemon=dx)
                    ix += 1
                    dx += 1
                if kind in c.CANCELS:
                    out["stopCpuObserver"] = obs(0)
                if kind == "throughput":
                    out.update(ms=10, ok=True, outputSha="AA")
                role = "daemon:" + tag
                before = dict(qpc=tick, qpcFrequency=1000, logicalCpus=16,
                              system=dict(idleTicks=0, kernelTicks=0, userTicks=0),
                              processes=[dict(role=role, pid=42, cpuTicks=0)])
                after = dict(qpc=tick+10, qpcFrequency=1000, logicalCpus=16,
                             system=dict(idleTicks=650, kernelTicks=800, userTicks=200),
                             processes=[dict(role=role, pid=42, cpuTicks=300)])
                out["hostLoadSample"] = dict(sampler="system-times-v1", valid=True, begin=before, end=after)
                tick += 20
                return out

            if not warmed:
                warm = measurement("warmupCancel", offset)
                warm.update({k:v for k,v in quiet_row("prefillCancel").items() if k != "kind"})
                warm.update(warmupKind="prefillCancel", discardFromTiming=True, afterMs=1500,
                            errorCode="cancelled", frames=gate.FRAMES)
                rows.append(warm)
                warmed = True
            for rep in range(offset, offset + reps):
                for kind in ("throughput", "prefillCancel", "prefillDeadline", "decodeCancel",
                             "streamCancel", "queuedCancel", "recover"):
                    rows.append(measurement(kind, rep))
    return rows


def find(rows, kind):
    return next(r for r in rows if r["kind"] == kind)


class Campaign(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        path = self.root / "manifest.json"
        path.write_bytes(MANIFEST)
        self.args = SimpleNamespace(labels=["newoff", "newon"], off_label="newoff", trace_label="newon",
                                    reps=30, installed_manifest=[f"{label}={PIN}={path}" for label in ("newoff","newon")])

    def test_full_matrix_warmup_excluded_and_raw_cells_retained(self):
        runs = [run(), run("newon", 2)]
        rows, report = c.preflight(runs, self.args)
        self.assertTrue(report["eligible_for_d2_screen"])
        self.assertFalse(report["release_authorized"])
        self.assertFalse(report["independent_acceptance"])
        self.assertEqual(len(report["cells"]), 84)
        self.assertEqual(sum(x["observations"] for x in report["cells"].values()), 2520)
        self.assertEqual(len(report["warmups_excluded_from_timing"]), 2)
        self.assertEqual(sum(r["kind"] == "warmupCancel" for r in rows), 2)

    def test_predeclared_warmup_and_functional_failures_not_dropped(self):
        for mutation in (
            lambda rows: rows[0].pop("campaignPlan"),
            lambda rows: rows[0]["campaignPlan"].update(warmupCount=2),
            lambda rows: rows.remove(find(rows, "warmupCancel")),
            lambda rows: rows.append(dict(find(rows, "warmupCancel"))),
            lambda rows: rows.insert(3, rows.pop(4)),
            lambda rows: find(rows, "warmupCancel").update(ack=False),
            lambda rows: find(rows, "warmupCancel").update(errorCode="internal"),
            lambda rows: find(rows, "warmupCancel").update(postTerminalRead="LATE_BYTES"),
            lambda rows: find(rows, "warmupCancel").update(discardFromTiming=False),
            lambda rows: find(rows, "prefillCancel").update(discardFromTiming=True),
        ):
            rows = run(reps=1, contexts=(8192,), threads=(1,))
            mutation(rows)
            with self.assertRaises((gate.BadInput, ValueError)):
                c.inspect_run(rows, self.args)

    def test_launch_scope_and_observer_fail_closed(self):
        for mutation in (
            lambda rows: rows[0]["campaignPlan"].update(idlePhysicalHostAttested=False),
            lambda rows: rows[0]["campaignPlan"].update(externalCpuDefinition="except-all-harness"),
            lambda rows: rows[0]["ompEnvironment"][0].update(value="ACTIVE"),
            lambda rows: find(rows, "daemon").update(ompPolicyLine=None),
            lambda rows: find(rows, "daemon")["ompPolicyLine"].update(origin="absent"),
            lambda rows: find(rows, "streamCancel").pop("stopCpuObserver"),
            lambda rows: find(rows, "decodeCancel").update(cancelIndexInvocation=0),
            lambda rows: find(rows, "prefillDeadline").update(invocationId="f"*32),
        ):
            rows = run(reps=1, contexts=(8192,), threads=(1,))
            mutation(rows)
            with self.assertRaises(gate.BadInput):
                c.inspect_run(rows, self.args)

    def test_exact_ten_percent_reject_and_no_pooling(self):
        runs = [run(), run("newon", 2)]
        for row in runs[0]:
            if row.get("kind") == "decodeCancel" and row["tag"] == "newoff-ctx8192-t0":
                row["hostLoadSample"]["end"]["system"]["idleTicks"] = 600
        _, report = c.preflight(runs, self.args)
        cell = report["cells"]["newoff-ctx8192-t0/decodeCancel"]
        self.assertEqual(cell["otherCpuPct"], 10.0)
        self.assertFalse(cell["eligible"])
        self.assertFalse(report["eligible_for_d2_screen"])
        self.assertTrue(report["cells"]["newon-ctx8192-t0/decodeCancel"]["eligible"])

    def test_weighted_not_row_average(self):
        runs = [run(), run("newon", 2)]
        row = find(runs[0], "decodeCancel")
        row["hostLoadSample"]["end"]["system"] = dict(idleTicks=50000, kernelTicks=80000, userTicks=20000)
        # Single long draw at ~50% outweighs 29 short 5% draws.
        _, report = c.preflight(runs, self.args)
        cell = report["cells"]["newoff-ctx8192-t0/decodeCancel"]
        self.assertGreater(cell["otherCpuPct"], 10)
        self.assertFalse(cell["eligible"])

    def test_invalid_sample_is_retained_not_averaged_away(self):
        runs = [run(), run("newon", 2)]
        find(runs[0], "prefillCancel").pop("hostLoadSample")
        find(runs[0], "decodeCancel")["hostLoadSample"]["begin"]["qpc"] = 1
        _, report = c.preflight(runs, self.args)
        cell = report["cells"]["newoff-ctx8192-t0/prefillCancel"]
        self.assertEqual(cell["observations"], 30)
        self.assertEqual(len(cell["invalid"]), 1)
        self.assertIsNone(cell["otherCpuPct"])
        self.assertEqual(len(report["cells"]["newoff-ctx8192-t0/decodeCancel"]["invalid"]), 1)
        self.assertFalse(cell["eligible"])

    def test_missing_cell_or_duplicate_repetition_refused(self):
        runs = [run(contexts=(8192,)), run("newon", 2)]
        _, report = c.preflight(runs, self.args)
        self.assertFalse(report["eligible_for_d2_screen"])
        self.assertFalse(report["cells"]["newoff-ctx16384-t0/prefillCancel"]["complete"])
        rows = run(reps=1, contexts=(8192,), threads=(1,))
        rows.remove(find(rows, "recover"))
        with self.assertRaises(gate.BadInput):
            c.inspect_run(rows, self.args)

    def test_wrong_manifest_pin_refused(self):
        runs = [run(), run("newon", 2)]
        find(runs[0], "identity")["manifest_sha256"] = "c"*64
        with self.assertRaises(gate.BadInput):
            c.preflight(runs, self.args)

    def test_split_invocations_keep_trace_queue_ids_local(self):
        a, b = dict(kind="decodeCancel", tag="newon-ctx8192-t1", requestId=1), dict(kind="decodeCancel", tag="newon-ctx8192-t1", requestId=2)
        traces = [{a["tag"]: stop_events("decodeCancel", a["requestId"], 1, 10)},
                  {b["tag"]: stop_events("decodeCancel", b["requestId"], 1, 20)}]
        with patch.object(gate, "load_traces", side_effect=traces) as loader:
            result = c.join_invocations(["a","b"], [[a],[b]], "newon")
            self.assertEqual(loader.call_count, 2)
        self.assertEqual(len(result), 2)
        self.assertTrue(all(not r["stages"]["incomplete"] for r in result))

    def test_cli_short_campaign_and_incomplete_directory_refuse(self):
        directory = self.root / "incomplete"
        directory.mkdir()
        common = [sys.executable, "-I", str(HERE / "n7_campaign_gate.py"), "--run", str(directory)]
        for manifest in self.args.installed_manifest:
            common += ["--installed-manifest", manifest]
        for flags in (["--reps", "29"], []):
            result = subprocess.run(common + flags, capture_output=True, text=True, cwd=self.root)
            self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("incomplete invocation", result.stdout)

    def test_cli_full_synthetic_preflight_never_claims_native_acceptance(self):
        common = [sys.executable, "-I", str(HERE / "n7_campaign_gate.py")]
        for label, ident in (("newoff", 1), ("newon", 2)):
            directory = self.root / label
            directory.mkdir()
            (directory / "DONE").write_text("done")
            (directory / "results.jsonl").write_text("".join(json.dumps(row)+"\n" for row in run(label, ident)),
                                                       encoding="utf-8")
            common += ["--run", str(directory)]
        for manifest in self.args.installed_manifest:
            common += ["--installed-manifest", manifest]
        result = subprocess.run(common+["--preflight-only"], capture_output=True, text=True, cwd=self.root)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertTrue(report["eligible_for_d2_screen"])
        self.assertFalse(report["release_authorized"])
        self.assertFalse(report["independent_acceptance"])
        native = subprocess.run(common, capture_output=True, text=True, cwd=self.root)
        self.assertEqual(native.returncode, 2, native.stdout[-500:])
        self.assertIn("traced warm-up lacks stop/release evidence", native.stdout)

    def test_harness_declares_plan_then_executes_warmup_once_before_counted_work(self):
        text = (HERE / "n7_packaged_stop_tail.ps1").read_text()
        self.assertLess(text.index("$invocation.campaignPlan ="), text.index("Rec $invocation"))
        self.assertLess(text.index("Rec $invocation"), text.index("$proc = Start-Process -FilePath"))
        self.assertIn("if ($V1Campaign -and -not $campaignWarmupDone)", text)
        self.assertLess(text.index("Rec $warm"), text.index("$campaignWarmupDone = $true"))
        self.assertLess(text.index("$campaignWarmupDone = $true"), text.index("Rec (Observe { Measure-Throughput })"))
        self.assertIn("$env:OMP_WAIT_POLICY -cne 'PASSIVE'", text)
        self.assertIn("$ompPolicy.policy -cne 'passive'", text)
        self.assertIn("$recovery = Observe", text)


if __name__ == "__main__":
    unittest.main()
