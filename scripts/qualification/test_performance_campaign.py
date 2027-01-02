"""Synthetic tests. No native model, installed GG-CORE, or hardware access."""
import copy
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from contextlib import redirect_stdout, redirect_stderr
from io import StringIO

import performance_campaign as p
from performance_campaign_metrics import prefix_fingerprints


def h(value):
    return sha256(value.encode()).hexdigest()


def fixture():
    case = lambda model: dict(id=model, model=model, model_manifest_sha256=h(model+"model"),
        tokenizer_sha256=h(model+"tokenizer"), license_sha256=h(model+"license"),
        input_sha256=h(model+"input"), rubric_sha256=h(model+"rubric"), settings_sha256=h(model+"settings"),
        context=4096, expected_input_tokens=16, max_output_tokens=32 if model.startswith("G") else 0,
        greedy=model.startswith("G"))
    build = lambda arm: {k:h(arm+k) for k in ("archive_sha256","exe_sha256","runtime_manifest_sha256","build_recipe_sha256")}
    cells=[]
    for model in sorted(p.MODELS):
        for arm in (["cpu","cuda"] if model in p.CUDA else ["cpu"]):
            for threads in ("8","auto"):
                for concurrency in ([1,4,8] if model=="G1" and threads=="auto" else [1]):
                    cid=f"{model}-{arm}-{threads}-{concurrency}"
                    cells.append(dict(id=cid,case=model,arm=arm,threads=threads,mode="warm",
                        concurrency=concurrency,waves=10 if concurrency==1 else 1,
                        invocation_id=cid+"-run",warmup_id=cid+"-warmup"))
    return dict(schema="gg-core-m34-m35-plan-v1",classification="SYNTHETIC",
        source_commit="a"*40,version="1.0.0-rc.1",
        host=dict(manifest_sha256=h("host"),gpu_device_sha256=h("gpu"),logical_cpus=16),
        security_profile_sha256=h("security"),builds={a:build(a) for a in ("cpu","cuda")},
        cases=[case(m) for m in sorted(p.MODELS)],cells=cells,max_bracket_slack_ms=10)


def snap(t,i,after=False,external=50):
    # Integer raw tick windows: total 1000, busy 500, daemon 500-external.
    return dict(qpc=t,qpcFrequency=1000,logicalCpus=16,
        system=dict(idleTicks=i*2000+(500 if after else 0),kernelTicks=i*2000+(600 if after else 0),
                    userTicks=i*2000+(400 if after else 0)),
        processes=[dict(role="daemon",pid=51,cpuTicks=i*2000+(500-external if after else 0),alive=True)])


def build_record(plan,cell,root):
    case=next(c for c in plan["cases"] if c["id"]==cell["case"])
    gen=case["model"].startswith("G")
    cid=cell["id"]
    raw={}
    for role in ("producer_receipt","host_counters","functional_evidence"):
        name=cid+"-"+role+".raw"
        data=(cid+":"+role+":SYNTHETIC only").encode()
        (root/name).write_bytes(data)
        raw[role]=dict(file=name,sha256=sha256(data).hexdigest())
    waves=[]
    for i in range(1,cell["waves"]+1):
        start=i*1000
        duration=200 if cell["arm"]=="cpu" else 100
        rows=[]
        for slot in range(1,cell["concurrency"]+1):
            rows.append(dict(slot=slot,id=f"{cid}-{i}-{slot}",start_qpc=start+1,end_qpc=start+1+duration,
                first_text_qpc=start+21 if gen else None,outcome="ok",failure_code=None,quality="PASS",
                accepted_tokens=16,completion_tokens=4 if gen else None,truncated=False,
                native_method="request-trace" if gen else "unmeasured",
                native_ttft_ns=10_000_000 if gen else None,prefill_ns=8_000_000 if gen else None,
                decode_ns=20_000_000 if gen else None,prefill_tokens=16 if gen else None,
                decode_commits=3 if gen else None,greedy_prefix_sha256=prefix_fingerprints([1,2,3,4]) if gen else None))
        waves.append(dict(wave=i,before=snap(start,i),after=snap(start+duration+2,i,True),
                          start_state=cell["mode"],reload_ns=None,requests=rows))
    return dict(schema="gg-core-m34-m35-record-v1",binding=p.binding(plan,case,cell),
        warmup=dict(id=cell["warmup_id"],outcome="cancelled",quiescent=True,start_qpc=1,end_qpc=500,qpc_frequency=1000),
        host_attestation=dict(idle_physical_host=True,no_build_download_vm_game=True),
        security={k:True for k in ("auth","sandbox","ingress","egress","offline")},
        controls={k:"PASS" for k in p.CONTROLS},device=dict(observed_arm=cell["arm"],
            offloaded_layers=15 if cell["arm"]=="cuda" else 0,
            device_sha256=plan["host"]["gpu_device_sha256"] if cell["arm"]=="cuda" else None),
        memory=dict(peak_rss_bytes=2048,peak_private_bytes=1024,rss_reclaimed_bytes=512,
            per_process_vram_peak_bytes=4096 if cell["arm"]=="cuda" else None,
            vram_reclaimed_bytes=1024 if cell["arm"]=="cuda" else None,load_ns=100,unload_ns=100),
        resolved_threads=8 if cell["threads"]=="8" else 16,raw=raw,waves=waves)


class CampaignTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.plan=fixture()
        self.plan_path=self.root/"plan.json"
        self.psha=self.write(self.plan_path,self.plan)
        self.index=dict(schema="gg-core-m34-m35-index-v1",plan_sha256=self.psha,records={})
        self.docs={}
        for cell in self.plan["cells"]:
            self.docs[cell["id"]]=build_record(self.plan,cell,self.root)
            self.save(cell["id"])

    def write(self,path,obj):
        data=json.dumps(obj,sort_keys=True,allow_nan=False).encode()
        path.write_bytes(data)
        return sha256(data).hexdigest()

    def save(self,cid):
        name=cid+".json"
        self.index["records"][cid]=dict(file=name,sha256=self.write(self.root/name,self.docs[cid]))

    def report(self):
        return p.screen(self.plan,self.index,self.root,self.psha)

    @property
    def cpu(self):
        return "G1-cpu-8-1"

    @property
    def cuda(self):
        return "G1-cuda-8-1"

    def change(self,cid,fn,status,reason=None):
        fn(self.docs[cid])
        self.save(cid)
        out=self.report()
        self.assertEqual(out["cells"][cid]["status"],status,out["cells"][cid])
        if reason:
            self.assertIn(reason,out["cells"][cid]["reasons"])
        self.assertFalse(out["metadata_screen_complete"])
        self.assertFalse(out["release_authorized"])
        return out

    def test_full_synthetic_campaign(self):
        out=self.report()
        self.assertTrue(out["metadata_screen_complete"],out["coverage_gaps"])
        self.assertEqual(len(out["cells"]),20)
        self.assertEqual(sum(c["sample_count"] for c in out["cells"].values()),184)
        self.assertEqual(out["classification"],"SYNTHETIC")
        self.assertEqual(out["status"],"HOLD")
        self.assertFalse(out["evidence_attested"])
        self.assertFalse(out["release_authorized"])
        self.assertEqual(out["owner_parity_tolerance"],"NOT_SET")
        self.assertEqual(len(out["pairs"]),6)
        self.assertTrue(all(x["cpu_to_cuda_client_latency_ratio"]["median"]==2 for x in out["pairs"]))
        self.assertTrue(all(x["parity"]=="OWNER_TOLERANCE_NOT_SET" for x in out["pairs"]))
        self.assertEqual(out["cells"][self.cpu]["native_prefill_tokens_per_s"]["median"],2000)
        self.assertEqual(out["cells"][self.cpu]["native_decode_commits_per_s"]["median"],150)

    def test_cli_pins_and_hold_semantics(self):
        path=self.root/"index.json"
        isha=self.write(path,self.index)
        with redirect_stdout(StringIO()) as out:
            rc=p.main(["--plan",str(self.plan_path),"--plan-sha256",self.psha,"--index",str(path),
                "--index-sha256",isha,"--bundle",str(self.root)])
        self.assertEqual(rc,0)
        self.assertEqual(json.loads(out.getvalue())["status"],"HOLD")
        with redirect_stderr(StringIO()):
            self.assertEqual(p.main(["--plan",str(self.plan_path),"--plan-sha256","0"*64,
                "--index",str(path),"--index-sha256",isha,"--bundle",str(self.root)]),1)

    def test_missing_cell_retained(self):
        del self.index["records"][self.cuda]
        self.assertEqual(self.report()["cells"][self.cuda]["status"],"NOT_RUN")
        self.assertFalse(self.report()["metadata_screen_complete"])

    def test_explicit_blocker_without_invented_samples(self):
        self.index["records"][self.cuda]={"status":"NOT_RUN","reason":"device-unavailable"}
        out=self.report()
        self.assertEqual(out["cells"][self.cuda],{"status":"NOT_RUN","reasons":["device-unavailable"]})
        self.assertFalse(out["metadata_screen_complete"])

    def test_exactly_ten_percent_is_invalid_cell(self):
        def f(d):
            for wave in d["waves"]:
                wave["after"]["processes"][0]["cpuTicks"]-=50
        self.change(self.cpu,f,"HOLD","external-cpu-not-strictly-below-10-percent")

    def test_negative_external_cpu_rejected(self):
        self.change(self.cpu,lambda d:d["waves"][0]["after"]["processes"][0].update(cpuTicks=2800),
                    "INVALID","invalid external CPU accounting")

    def test_tick_weighted_not_mean(self):
        # First wave 200/5000 (4%); nine waves 120/1000 (12%).
        # Unweighted mean 11.2% would fail; correct weighted 9.14% passes.
        d=self.docs[self.cpu]
        first=d["waves"][0]
        first["after"]["system"].update(idleTicks=4500,kernelTicks=5000,userTicks=4000)
        first["after"]["processes"][0]["cpuTicks"]=4300
        for wave in d["waves"][1:]:
            for k in ("before","after"):
                for field in wave[k]["system"]:
                    wave[k]["system"][field]+=5000
                wave[k]["processes"][0]["cpuTicks"]+=5000
            wave["after"]["processes"][0]["cpuTicks"]-=70
        self.save(self.cpu)
        out=self.report()["cells"][self.cpu]
        self.assertEqual(out["status"],"OBSERVED_REVIEW",out)
        self.assertEqual(out["external_cpu"]["capacity_ticks"],14000)
        self.assertEqual(out["external_cpu"]["external_ticks"],1280)

    def test_warmup_cancellation_required(self):
        self.change(self.cpu,lambda d:d["warmup"].update(quiescent=False),"HOLD","warmup-cancel-or-quiescence-unconfirmed")

    def test_failed_request_visible_not_dropped(self):
        def f(d):
            d["waves"][0]["requests"][0].update(outcome="failed",failure_code="synthetic-error",quality="FAIL")
        out=self.change(self.cpu,f,"HOLD","request-failure")
        self.assertEqual(out["cells"][self.cpu]["outcome_counts"]["failed"],1)
        self.assertEqual(out["cells"][self.cpu]["sample_count"],10)
        self.assertEqual(out["cells"][self.cpu]["client_total_ms"]["n"],9)

    def test_native_ttft_not_substituted(self):
        def f(d):
            r=d["waves"][0]["requests"][0]
            r.update(native_method="serial-phase-delta",native_ttft_ns=None)
        out=self.change(self.cpu,f,"HOLD","native-phase-or-ttft-unmeasured")
        self.assertEqual(out["cells"][self.cpu]["client_first_text_ms"]["n"],10)
        self.assertEqual(out["cells"][self.cpu]["native_ttft_ns"]["n"],9)

    def test_concurrent_aggregate_forbidden(self):
        cid="G1-cpu-auto-4"
        self.change(cid,lambda d:d["waves"][0]["requests"][0].update(native_method="serial-phase-delta",native_ttft_ns=None),
                    "INVALID","aggregate phases cannot prove concurrent attribution or native TTFT")

    def test_cpu_fallback_is_not_cuda(self):
        self.change(self.cuda,lambda d:d["device"].update(observed_arm="cpu",offloaded_layers=0),
                    "HOLD","native-device-or-offload-unconfirmed")

    def test_vram_not_device_presence(self):
        self.change(self.cuda,lambda d:d["memory"].update(per_process_vram_peak_bytes=None),
                    "HOLD","process-vram-or-reclaim-unmeasured")

    def test_security_regression(self):
        self.change(self.cpu,lambda d:d["security"].update(auth=False),"HOLD","security-parity-not-recorded")

    def test_recovery_failure(self):
        self.change(self.cpu,lambda d:d["controls"].update(deadline="FAIL"),"HOLD","functional-recovery-not-pass")

    def test_artifact_source_drift(self):
        self.change(self.cpu,lambda d:d["binding"].update(source_commit="e"*40),"INVALID","plan/receipt binding mismatch")

    def test_historical_cannot_pass_current_plan(self):
        self.change(self.cpu,lambda d:d["binding"].update(source_commit="fd9ee79574dfca8ba860b2e579bbce5555f0c6b0",version="0.10.0-rc.1"),
                    "INVALID","plan/receipt binding mismatch")

    def test_raw_bytes_tampered(self):
        (self.root/self.docs[self.cpu]["raw"]["producer_receipt"]["file"]).write_bytes(b"altered")
        self.assertEqual(self.report()["cells"][self.cpu]["status"],"INVALID")

    def test_duplicate_raw_evidence_refused(self):
        self.change(self.cuda,lambda d:d.update(raw=copy.deepcopy(self.docs[self.cpu]["raw"])),"INVALID","raw invocation evidence reused")

    def test_duplicate_request_replay(self):
        self.change(self.cpu,lambda d:d["waves"][1]["requests"][0].update(id=d["waves"][0]["requests"][0]["id"]),
                    "INVALID","duplicate/invalid request identity")

    def test_input_truncation(self):
        self.change(self.cpu,lambda d:d["waves"][0]["requests"][0].update(truncated=True,accepted_tokens=12),
                    "HOLD","input-truncated")

    def test_incomplete_wave(self):
        self.change(self.cpu,lambda d:d["waves"].pop(),"INVALID","incomplete cell waves")

    def test_unmatched_resolved_threads(self):
        cid="G1-cuda-auto-1"
        self.docs[cid]["resolved_threads"]=15
        self.save(cid)
        out=self.report()
        self.assertTrue(any(x.get("reason")=="resolved-thread-count-mismatch" for x in out["pairs"]))
        self.assertFalse(out["metadata_screen_complete"])

    def test_greedy_divergence_described_not_accepted(self):
        self.docs[self.cuda]["waves"][0]["requests"][0]["greedy_prefix_sha256"]=prefix_fingerprints([1,2,9,4])
        self.save(self.cuda)
        out=self.report()
        pair=next(x for x in out["pairs"] if x["arms"].get("cpu")==self.cpu)
        self.assertEqual(pair["greedy_prefixes"][0]["common_tokens"],2)
        self.assertFalse(pair["greedy_prefixes"][0]["exact_equal"])
        self.assertEqual(pair["parity"],"OWNER_TOLERANCE_NOT_SET")

    def test_unmatched_plan_arm_visible(self):
        self.plan["cells"]=[c for c in self.plan["cells"] if c["id"]!=self.cuda]
        del self.index["records"][self.cuda]
        out=self.report()
        self.assertIn("G1/cuda/8/1",out["coverage_gaps"])
        self.assertFalse(out["metadata_screen_complete"])

    def test_concurrency_requires_actual_overlap(self):
        cid="G1-cpu-auto-4"
        def f(d):
            row=d["waves"][0]["requests"][0]
            row.update(end_qpc=row["start_qpc"]+1,first_text_qpc=None,native_method="unmeasured",
                       native_ttft_ns=None,prefill_ns=None,decode_ns=None,prefill_tokens=None,decode_commits=None)
            for r in d["waves"][0]["requests"][1:]:
                r["start_qpc"]+=2
        self.change(cid,f,"INVALID","concurrency not evidenced by overlapping requests")

    def test_daemon_switch_between_waves(self):
        def f(d):
            for point in ("before","after"):
                d["waves"][1][point]["processes"][0]["pid"]=52
        self.change(self.cpu,f,"INVALID","daemon PID changed during invocation")

    def test_host_window_padding_refused(self):
        self.change(self.cpu,lambda d:d["waves"][0]["after"].update(qpc=1500),
                    "INVALID","host window exceeds predeclared bracket slack")

    def test_quality_refusal_not_clean_timing(self):
        self.change(self.cpu,lambda d:d["waves"][0]["requests"][0].update(quality="FAIL"),
                    "HOLD","quality-not-pass")

    def test_prefix_helper_exports_no_raw_ids(self):
        hashes=prefix_fingerprints([1,2,3])
        self.assertEqual(len(hashes),3)
        self.assertTrue(all(p.digest(v) for v in hashes))
        self.assertEqual(hashes[:2],prefix_fingerprints([1,2,9])[:2])

    def test_plan_cannot_use_old_fixture_ids(self):
        self.plan["cases"][0]["model"]="F01"
        with self.assertRaisesRegex(ValueError,"case/model identity"):
            p.plan_check(self.plan)

    def test_duplicate_and_nonfinite_json_refused(self):
        for raw in (b'{"a":1,"a":2}',b'{"a":NaN}',b'{"a":1e999}'):
            with self.assertRaises(ValueError):
                p.strict(raw)

    def test_bundle_path_traversal_refused(self):
        with self.assertRaises(ValueError):
            p.safe_path(self.root,"../secret")

    def test_symlink_evidence_refused(self):
        path=self.root/"link"
        try:
            path.symlink_to(self.plan_path)
        except OSError:
            self.skipTest("host cannot create symlink")
        with self.assertRaises(ValueError):
            p.pinned(path,self.psha)


if __name__=="__main__":
    unittest.main()
