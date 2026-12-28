"""Synthetic regression controls for warmed-empty reclamation measurements."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import adaptive_native_lib as lib
import cold_switch_baseline as b
import cold_switch_recheck as recheck
import cold_switch_native as native
import test_cold_switch_recheck as older


def snap(at, loaded=False, handle=1, pid=42):
    return {"pid":pid, "models":[{"model_id":"low","handle_id":handle,"state":"ready"}] if loaded else [],
            "ready_exit":0 if loaded else 1, "live_exit":0, "at_ms":at}


def empty(at):
    return {"before":snap(at-100),"start_ms":at,"end_ms":at+30000,"after":snap(at+30100)}


def operation(at, loaded, handle):
    return {"exit":0, "started_ms":at, "state":snap(at+500,loaded,handle)}


def fixture(gpu=True):
    data, rows=older.fixture(gpu)
    # Shift the old journey to leave enough time for both baselines.
    shift=100000
    for s in data["switches"]+[data["drain_refusal"],data["failed_target"]]:
        s["began_ms"]+=shift
        s["completed_ms"]+=shift
        s["probes_completed_ms"]=s["completed_ms"]+5000
    for k in data["unload_timing"]:
        data["unload_timing"][k]+=shift
    end=data["unload_timing"]["completed_ms"]
    for row in rows:
        row["t_ms"]+=shift
    for row in data["vram"]["samples"]:
        row["t_ms"]+=shift
    def sample(t):
        # Warm empty includes persistent allocation; final can have more.
        private, ws, handles = (50,40,20) if t < 32000 else (70,55,25) if t < 100000 else (100,90,30)
        if t >= end:
            private,ws,handles=75,60,27
        # Distinct tier plateaus, high steady, low monotonically increases one MiB per trip.
        for i,s in enumerate(data["switches"]):
            if s["completed_ms"] <= t <= s["began_ms"]+24000:
                private,ws,handles=(200,180,40) if i%2==0 else (100+i//2,90,30)
        return dict(t_ms=t,pid=42,process_started_ms=1,handle_count=handles,private_bytes=private<<20,
                    working_set_bytes=ws<<20,job_found=True,job_limit_bytes=str(recheck.LIMIT),
                    job_peak_bytes=str(300<<20))
    rows=[sample(t) for t in range(250,end+40000,250)]
    data["empty_baseline"]={"cold_empty":empty(1000),"warm_load":operation(32000,True,11),
                            "warm_served":True,"warm_unload":operation(36000,False,11),
                            "warm_empty":empty(40000),"journey_load":operation(72000,True,12),
                            "final_empty":empty(end+2000)}
    data["collector_status"]="COMPLETE"
    data["exe_sha256_after"]=data["exe_sha256"]
    data["stop"]["sampler_exit"]=0
    if gpu:
        # Cold GPU PID is not yet listed. Warm and final are covered.
        raw=[]
        for t in range(500,end+40000,500):
            available=t>=32000
            value=22 if t<100000 else 100 if t<end else 26
            raw.append(dict(t_ms=t,available=available,used_mib=value if available else None,
                            reason=None if available else "process_not_listed"))
        data["vram"]["samples"]=raw
    return data,rows


class Report(unittest.TestCase):
    def setUp(self):
        self.data,self.rows=fixture()

    def evaluate(self):
        return b.evaluate(self.data,self.rows)

    def incomplete(self,key):
        out=self.evaluate()
        self.assertEqual(out["status"],"INCOMPLETE",out)
        self.assertFalse(out["checks"][key])
        self.assertIs(out["reclamation_proven"],False)

    def test_warm_baseline_residual_and_drift_not_pass(self):
        result=self.evaluate()
        self.assertEqual(result["status"],"OBSERVED",result)
        self.assertIs(result["reclamation_proven"],False)
        self.assertEqual(result["deltas"]["private_bytes"],
                         {"final_minus_cold":25<<20,"final_minus_warm":5<<20})
        self.assertEqual(result["deltas"]["handle_count"]["final_minus_warm"],2)
        self.assertEqual(result["deltas"]["vram_mib"],{"final_minus_cold":None,"final_minus_warm":4})
        self.assertEqual(len(result["tiers"]["high"]["windows"]),10)
        self.assertEqual(result["tiers"]["high"]["drift"]["private_bytes"]["last_minus_first"],0)
        self.assertGreater(result["tiers"]["low"]["drift"]["private_bytes"]["last_minus_first"],0)

    def test_cpu_only_never_fabricates_gpu_zero(self):
        out=b.evaluate(*fixture(False))
        self.assertEqual(out["status"],"OBSERVED",out)
        self.assertNotIn("vram_mib",out["deltas"])

    def test_legacy_has_explicit_absence(self):
        del self.data["empty_baseline"]
        self.assertEqual(self.evaluate(), {"status":"NOT_RECORDED","reclamation_proven":False})

    def test_not_empty_ready_wrong_pid(self):
        for change in ({"models":[{"model_id":"leak"}]},{"ready_exit":0},{"live_exit":1},{"pid":True},{"pid":43}):
            with self.subTest(change=change):
                self.data,self.rows=fixture()
                self.data["empty_baseline"]["warm_empty"]["before"].update(change)
                self.incomplete("empty_windows")

    def test_pid_and_process_identity_bound_every_row(self):
        for change in ({"pid":43},{"pid":True},{"process_started_ms":2},{"handle_count":True}):
            with self.subTest(change=change):
                self.data,self.rows=fixture()
                self.rows[100].update(change)
                self.incomplete("same_process_samples")

    def test_coverage_gap_before_after_and_between(self):
        for start in (1000,15000,self.data["empty_baseline"]["final_empty"]["end_ms"]-2000):
            with self.subTest(start=start):
                self.data,self.rows=fixture()
                self.rows=[r for r in self.rows if not start<=r["t_ms"]<=start+1500]
                self.incomplete("cpu_baseline_coverage")

    def test_vram_missing_warm_or_final_is_not_zero(self):
        for base in ("warm_empty","final_empty"):
            self.data,self.rows=fixture()
            win=self.data["empty_baseline"][base]
            for row in self.data["vram"]["samples"]:
                if win["start_ms"]<=row["t_ms"]<=win["end_ms"]:
                    row.update(available=False,used_mib=None,reason="process_not_listed")
            self.incomplete("warm_gpu_baseline_coverage")
            self.assertIsNone(self.evaluate()["windows"][base]["vram_mib"])

    def test_vram_wrong_pid(self):
        self.data["vram"]["pid"]=1
        self.incomplete("gpu_sample_identity")

    def test_process_online_windows_strictly_ordered(self):
        self.data["empty_baseline"]["journey_load"]["state"]["models"][0]["handle_id"]=11
        self.incomplete("ordered_lifecycle")

    def test_load_must_follow_cold_and_unload_follow_load(self):
        for name,at in (("warm_load",5),("warm_unload",31900),("journey_load",35000)):
            self.data,self.rows=fixture()
            self.data["empty_baseline"][name]["started_ms"]=at
            self.incomplete("ordered_lifecycle")

    def test_binary_changed(self):
        self.data["exe_sha256_after"]="d"*64
        self.incomplete("binary_unchanged")

    def test_warm_must_actually_serve(self):
        self.data["empty_baseline"]["warm_served"]=False
        self.incomplete("warm_inference")

    def test_failed_sampler_or_collector(self):
        for change in ({"collector_status":"INCOMPLETE"},{"stop":{"exit":0,"sampler_exit":1}}):
            self.data,self.rows=fixture()
            self.data.update(change)
            self.incomplete("collector_complete")

    def test_missing_resident_coverage(self):
        at=self.data["switches"][1]["began_ms"]
        self.rows=[r for r in self.rows if not at-6000<=r["t_ms"]<=at-4000]
        self.incomplete("resident_windows_covered")

    def test_probe_overlaps_resident_window(self):
        self.data["switches"][0]["probes_completed_ms"]=self.data["switches"][1]["began_ms"]-2000
        self.assertEqual(self.evaluate()["status"],"INCOMPLETE")

    def test_screen_consumes_observation_without_upgrading_to_acceptance(self):
        with tempfile.TemporaryDirectory() as t:
            path=Path(t)
            (path/"cold-switch.json").write_text(json.dumps(self.data))
            (path/"memory-switch.jsonl").write_text("".join(json.dumps(r)+"\n" for r in self.rows))
            out=recheck.screen(path)
            self.assertTrue(out["checks"]["same_process_baseline_observed"])
            self.assertFalse(out["evidence_attested"])
            self.assertFalse(out["memory_baseline"]["reclamation_proven"])
            self.data["exe_sha256_after"]="0"*64
            (path/"cold-switch.json").write_text(json.dumps(self.data))
            self.assertFalse(recheck.screen(path)["checks"]["same_process_baseline_observed"])


class Collection(unittest.TestCase):
    def test_empty_and_loaded_probe_strict(self):
        d=Mock()
        d.proc.pid=42
        d.cli.side_effect=[{"exit":0,"out":'{"models":[]}'},{"exit":0},{"exit":1}]
        self.assertTrue(b.empty_snapshot(b.snapshot(d,clock=lambda:10),42))
        d.cli.side_effect=[{"exit":0,"out":'{"models":[{"model_id":"low","handle_id":true,"state":"ready"}]}'},
                           {"exit":0},{"exit":0}]
        with self.assertRaisesRegex(ValueError,"baseline-registry-identity"):
            b.snapshot(d)
        d.cli.side_effect=[{"exit":1,"out":'{"models":[]}'}]
        with self.assertRaisesRegex(ValueError,"baseline-registry-unavailable"):
            b.snapshot(d)

    def test_window_requires_empty_at_both_boundaries(self):
        d=Mock()
        d.proc.pid=42
        with patch.object(b,"snapshot",side_effect=[snap(10),snap(31020)]) as probe:
            sleep=Mock()
            win=b.empty_window(d,sleep=sleep,clock=lambda:20)
        self.assertEqual(probe.call_count,2)
        sleep.assert_called_once_with(31.0)
        self.assertEqual(win["end_ms"]-win["start_ms"],30000)
        with patch.object(b,"snapshot",side_effect=[snap(10),snap(31020,True)]):
            with self.assertRaisesRegex(ValueError,"baseline-not-empty-after"):
                b.empty_window(d,sleep=Mock(),clock=lambda:20)

    def test_warm_load_serve_release_reload_sequence(self):
        d=Mock()
        d.proc.pid=42
        events=[]
        prove=lambda: (events.append("serve") or {"short":"a","long":"b"})
        with patch.object(b,"wait_state",side_effect=lambda *a:events.append("wait")), \
             patch.object(b,"empty_window",side_effect=lambda *a:(events.append("empty") or {})), \
             patch.object(b,"load_low",side_effect=lambda *a:(events.append("load") or {})), \
             patch.object(b,"unload_low",side_effect=lambda *a:(events.append("unload") or {})):
            record={}
            b.prepare(d,"model",prove,record)
        self.assertEqual(events,["wait","empty","load","serve","unload","empty","load"])
        self.assertTrue(record["warm_served"])
        with patch.object(b,"wait_state"),patch.object(b,"empty_window"),patch.object(b,"load_low"),patch.object(b,"unload_low") as unload:
            with self.assertRaisesRegex(ValueError,"baseline-warm-inference-refused"):
                b.prepare(d,"model",lambda:{"short":None,"long":"ok"},{})
            unload.assert_not_called()

    def test_opt_in_requires_ten_trips_and_fresh_disjoint_stage(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t)
            paths=[str(root/name) for name in ("exe","run","out","low","high")]
            with patch.object(native.sys,"argv",["collector",*paths,"3","--empty-baseline"]), \
                 patch.object(native,"stage") as stage:
                with self.assertRaisesRegex(ValueError,"ten trips"):
                    native.main()
                stage.assert_not_called()
            (root/"run").mkdir()
            (root/"run"/"prior").write_text("keep")
            with patch.object(native.sys,"argv",["collector",*paths,"10","--empty-baseline"]), \
                 patch.object(native,"stage") as stage:
                with self.assertRaisesRegex(ValueError,"fresh disjoint"):
                    native.main()
                stage.assert_not_called()
            self.assertEqual((root/"run"/"prior").read_text(),"keep")

    def test_empty_daemon_uses_no_preload_arguments_or_env(self):
        with tempfile.TemporaryDirectory() as t, patch.object(lib.subprocess,"CREATE_NEW_CONSOLE",1,create=True), \
                patch.object(lib.subprocess,"Popen") as spawn:
            with patch.dict(lib.os.environ,{"GG_CORE_PRELOAD_MODELS":"unapproved.gguf"}):
                d=lib.Daemon(t,"gg-core-cli.exe",{},"test")
                d.start(None,None,t)
            args=spawn.call_args_list[0]
            self.assertEqual(args.args[0],["gg-core-cli.exe","serve"])
            self.assertNotIn("GG_CORE_PRELOAD_MODELS",args.kwargs["env"])
            d.start("models/low.gguf","low",t)
            self.assertEqual(spawn.call_args_list[2].args[0],
                             ["gg-core-cli.exe","serve","--model","models/low.gguf","--model-id","low"])

if __name__ == "__main__":
    unittest.main()
