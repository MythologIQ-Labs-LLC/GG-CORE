"""Mock transport, clock and receipt tests; no native daemon or socket."""
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest
from contextlib import redirect_stdout,redirect_stderr
from io import StringIO
import threading

import performance_campaign as gate
import performance_campaign_normalize as norm
import performance_capture_core as core
import performance_campaign_capture as cap
from test_performance_campaign import fixture, build_record


class Clock:
    def __init__(self):
        self.n=100
        self.lock=threading.Lock()
    def __call__(self):
        with self.lock:
            self.n+=1
            return self.n


class FakeClient:
    def __init__(self,model="G1",malformed=None):
        self.model=model
        self.malformed=malformed
        self.msg=None
        self.frames=0
    def __enter__(self):
        return self
    def __exit__(self,*args):
        pass
    def send(self,msg):
        self.msg=msg
    def receive(self,deadline):
        if self.msg["type"]=="handshake":
            return dict(type="handshake_ack",session_id="not-recorded-session",protocol_version="V1",
                        features=[] if self.malformed=="no-feature" else ["typed_inference_v1"])
        rid=self.msg["request_id"]
        if self.model=="E":
            return dict(type="typed_inference_response",request_id=rid,
                        result=dict(kind="embedding",dimensions=2,vector=[0.1,0.2]))
        if self.model=="C":
            return dict(type="typed_inference_response",request_id=rid,
                        result=dict(kind="classification",label="positive",confidence=0.8,
                                    all_labels=[dict(label="positive",confidence=0.8)]))
        self.frames+=1
        if self.malformed=="transport":
            raise OSError("private text not retained")
        if self.malformed=="deadline":
            raise TimeoutError()
        if self.malformed=="raw-token":
            return dict(type="stream_chunk",request_id=rid,token=42,text="hidden",is_final=True)
        if self.malformed=="wrong-id":
            rid+=1
        if self.malformed=="refusal":
            return dict(type="stream_chunk",request_id=rid,token=0,text=None,is_final=True,error="secret",error_code="model_not_loaded")
        if self.frames==1:
            return dict(type="stream_chunk",request_id=rid,token=0,text="synthetic text",is_final=False)
        return dict(type="stream_chunk",request_id=rid,token=0,text=None,is_final=True,
                    prompt_tokens=16,completion_tokens=4,finish_reason="stop")


def settings(case):
    return dict(schema="gg-core-m34-m35-wire-settings-v1",model_id="fixture",timeout_ms=1000,
                stream=case["model"].startswith("G"),temperature_milli=0,top_p_ppm=1000000,
                top_k=40,runtime_settings_sha256="b"*64)


class CaptureTests(unittest.TestCase):
    def sample(self,model="G1",malformed=None):
        case=next(c for c in fixture()["cases"] if c["model"]==model)
        qpc=Clock()
        client=FakeClient(model,malformed)
        core.authenticate(client,"private-auth-token",case,1)
        return core.sample(client,case,settings(case),"synthetic",7,1,"req-test",qpc,1)

    def test_generation_terminal_counts_no_text_or_secret(self):
        row=self.sample()
        self.assertEqual(row["outcome"],"ok")
        self.assertEqual(row["accepted_tokens"],16)
        self.assertEqual(row["completion_tokens"],4)
        self.assertLess(row["start_qpc"],row["first_text_qpc"])
        self.assertLess(row["first_text_qpc"],row["end_qpc"])
        self.assertNotIn("synthetic text",json.dumps(row))
        self.assertNotIn("native_ttft_ns",row)

    def test_typed_cannot_fabricate_tokens_or_first_text(self):
        for model in ("E","C"):
            row=self.sample(model)
            self.assertEqual(row["outcome"],"ok")
            self.assertIsNone(row["accepted_tokens"])
            self.assertIsNone(row["first_text_qpc"])
            self.assertNotIn("vector",row)
            self.assertNotIn("label",row)

    def test_typed_requires_feature(self):
        with self.assertRaisesRegex(ValueError,"typed inference unavailable"):
            self.sample("E","no-feature")

    def test_raw_ids_rejected(self):
        row=self.sample(malformed="raw-token")
        self.assertEqual(row["outcome"],"failed")
        self.assertNotIn("hidden",json.dumps(row))

    def test_request_id_must_match(self):
        self.assertEqual(self.sample(malformed="wrong-id")["outcome"],"failed")

    def test_refusal_without_error_text(self):
        row=self.sample(malformed="refusal")
        self.assertEqual(row["failure_code"],"model_not_loaded")
        self.assertEqual(row["outcome"],"refused")
        self.assertNotIn("secret",json.dumps(row))

    def test_transport_and_deadline_preserve_actual_attempt(self):
        for mode,outcome in (("transport","failed"),("deadline","deadline")):
            row=self.sample(malformed=mode)
            self.assertEqual(row["outcome"],outcome)
            self.assertLess(row["start_qpc"],row["end_qpc"])
            self.assertNotIn("private text",json.dumps(row))

    def test_wave_records_once_and_aborts_failure(self):
        plan=fixture()
        cell=deepcopy(plan["cells"][0]);cell.update(waves=3)
        case=next(c for c in plan["cases"] if c["id"]==cell["case"])
        clock=Clock()
        waves,host,abort=core.capture_waves(cell,case,settings(case),"synthetic","token",
             lambda timeout:FakeClient(case["model"],"transport") if case["model"].startswith("G") else FakeClient(case["model"]),
             lambda:{"qpc":clock()},clock)
        # C/E fake always succeeds, so use explicit G1 case for failure separately.
        self.assertEqual(len(host),len(waves))
        cell=deepcopy(next(c for c in plan["cells"] if c["case"]=="G1" and c["concurrency"]==1));cell["waves"]=3
        case=next(c for c in plan["cases"] if c["model"]=="G1")
        waves,host,abort=core.capture_waves(cell,case,settings(case),"synthetic","token",
             lambda timeout:FakeClient("G1","transport"),lambda:{"qpc":clock()},clock)
        self.assertEqual(abort,"request-or-admission-failed")
        self.assertEqual(len(waves),1)
        self.assertEqual(waves[0]["requests"][0]["outcome"],"failed")

    def test_journal_records_failed_wave_once(self):
        plan=fixture(); cell=deepcopy(next(c for c in plan["cells"] if c["case"]=="G1" and c["concurrency"]==1))
        case=next(c for c in plan["cases"] if c["model"]=="G1"); cell["waves"]=3
        clock=Clock(); journal=[]
        waves,hosts,abort=core.capture_waves(cell,case,settings(case),"synthetic","token",
            lambda timeout:FakeClient("G1","transport"),lambda:{"qpc":clock()},clock,
            lambda p,h:journal.append((p,h)))
        self.assertEqual(journal,list(zip(waves,hosts)))
        self.assertEqual(len(journal),1)
        self.assertIsNotNone(abort)

    def test_strict_wire_does_not_accept_ambiguous_json(self):
        for raw in (b'{"type":"x","type":"y"}', b'{"type":"x","n":NaN}',
                    b'{"type":"x","n":1e999}',b'[]'):
            with self.assertRaises(ValueError): cap.strict_wire(raw)
        self.assertEqual(cap.strict_wire(b'{"type":"x","n":1.5}')["n"],1.5)

    def test_model_manifest_rejects_digest_change_and_traversal(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d); files=[]; case={}
            for role in ("model","tokenizer","license"):
                data=role.encode(); (root/role).write_bytes(data); pin=sha256(data).hexdigest()
                files.append(dict(path=role,role=role,sha256=pin)); case[role+"_sha256"]=pin
            doc=dict(schema="gg-core-m34-m35-model-files-v1",files=files)
            cap.verify_model_manifest(json.dumps(doc).encode(),root,case)
            bad=deepcopy(doc); bad["files"][0]["path"]="../model"
            with self.assertRaises(ValueError): cap.verify_model_manifest(json.dumps(bad).encode(),root,case)
            (root/"model").write_bytes(b"changed")
            with self.assertRaises(ValueError): cap.verify_model_manifest(json.dumps(doc).encode(),root,case)

    def test_wire_settings_must_match_greedy(self):
        case=next(c for c in fixture()["cases"] if c["model"]=="G1")
        with self.assertRaises(ValueError):
            core.settings_check(dict(settings(case),temperature_milli=100),case)


class NormalizeTests(unittest.TestCase):
    def setUp(self):
        t=tempfile.TemporaryDirectory();self.addCleanup(t.cleanup);self.root=Path(t.name)
        self.plan=fixture()
        self.cell=next(c for c in self.plan["cells"] if c["id"]=="G1-cpu-8-1")
        self.psha=self.write("plan.json",self.plan)
        doc=build_record(self.plan,self.cell,self.root)
        self.producer=dict(schema="gg-core-m34-m35-capture-v1",plan_sha256=self.psha,
            binding=doc["binding"],daemon_pid=51,warmup=doc["warmup"],warmup_sha256="d"*64,
            runtime={"manifest_sha256":self.plan["builds"]["cpu"]["runtime_manifest_sha256"],
                     "producer":self.plan["source_commit"]},
            version={"commit":self.plan["source_commit"],"version":self.plan["version"],"protocol_version":"V1"},
            abort=None,post_custody=True,waves=[])
        self.host=dict(schema="gg-core-m34-m35-host-capture-v1",plan_sha256=self.psha,binding=doc["binding"],
                       daemon_pid=51,waves=[])
        for w in doc["waves"]:
            reqs=[]
            for r in w["requests"]:
                reqs.append({**{k:r[k] for k in ("slot","id","start_qpc","end_qpc","first_text_qpc",
                            "outcome","failure_code","accepted_tokens","completion_tokens")},
                             "wire_id":w["wave"],"finish_reason":"stop","visible_chars":10})
            self.producer["waves"].append(dict(wave=w["wave"],requests=reqs))
            self.host["waves"].append(dict(wave=w["wave"],before=w["before"],after=w["after"]))
        self.prod_sha=self.write("producer.json",self.producer)
        self.host_sha=self.write("host.json",self.host)
        self.fn=norm.template(self.psha,self.producer,self.prod_sha,self.host_sha)

    def write(self,name,doc):
        raw=json.dumps(doc,sort_keys=True).encode();(self.root/name).write_bytes(raw)
        return sha256(raw).hexdigest()

    def normalize(self):
        refs={ "producer_receipt":dict(file="producer.json",sha256=self.prod_sha),
               "host_counters":dict(file="host.json",sha256=self.host_sha),
               "functional_evidence":dict(file="functional.json",sha256=self.write("functional.json",self.fn))}
        return norm.normalize(self.plan,self.psha,self.producer,self.host,self.fn,self.root,refs)

    def test_empty_supplement_preserves_observed_client_and_unknowns(self):
        doc=self.normalize()
        row=doc["waves"][0]["requests"][0]
        self.assertEqual(row["accepted_tokens"],16)
        self.assertIsNone(row["native_ttft_ns"])
        self.assertIsNone(row["truncated"])
        self.assertIsNone(doc["resolved_threads"])
        self.assertEqual(row["quality"],"NOT_RUN")
        pin=self.write("normalized.json",doc)
        idx=dict(schema="gg-core-m34-m35-index-v1",plan_sha256=self.psha,
                 records={self.cell["id"]:dict(file="normalized.json",sha256=pin)})
        result=gate.screen(self.plan,idx,self.root,self.psha)
        r=result["cells"][self.cell["id"]]
        self.assertEqual(r["status"],"HOLD",r)
        self.assertEqual(r["sample_count"],10)
        self.assertEqual(r["client_total_ms"]["n"],10)
        self.assertIn("native-phase-or-ttft-unmeasured",r["reasons"])
        self.assertIn("input-truncation-unmeasured",r["reasons"])
        self.assertFalse(result["release_authorized"])

    def test_cross_host_or_plan_rejected(self):
        self.host["daemon_pid"]=52
        with self.assertRaisesRegex(ValueError,"capture identity"):
            self.normalize()

    def test_attachment_required_for_claim(self):
        self.fn["controls"]["cancel"]="PASS"
        with self.assertRaisesRegex(ValueError,"without verified attachment"):
            self.normalize()

    def supplement(self):
        digest=self.write("native.json",{"synthetic":True})
        self.fn["attachments"]=[dict(file="native.json",sha256=digest)]
        row=self.producer["waves"][0]["requests"][0]
        s=dict(anchor={k:row[k] for k in norm.ANCHORS},evidence_sha256=digest,quality="PASS",truncated=False,
               accepted_tokens=16,completion_tokens=4,native_method="request-trace",native_ttft_ns=1000,
               prefill_ns=1000,decode_ns=1000,prefill_tokens=16,decode_commits=3,greedy_prefix_sha256=None)
        self.fn["requests"]={row["id"]:s}
        return s

    def test_native_supplement_requires_exact_request_anchor(self):
        s=self.supplement()
        s["anchor"]["start_qpc"]+=1
        with self.assertRaisesRegex(ValueError,"anchor/evidence mismatch"):
            self.normalize()

    def test_wire_count_cannot_be_overwritten(self):
        s=self.supplement();s["accepted_tokens"]=17
        with self.assertRaisesRegex(ValueError,"overwrites wire token count"):
            self.normalize()

    def test_valid_supplement_is_not_copied_to_other_requests(self):
        self.supplement()
        doc=self.normalize()
        self.assertEqual(doc["waves"][0]["requests"][0]["native_ttft_ns"],1000)
        self.assertIsNone(doc["waves"][1]["requests"][0]["native_ttft_ns"])

    def test_broken_attachment_refused(self):
        self.supplement();(self.root/"native.json").write_text("changed")
        with self.assertRaisesRegex(ValueError,"SHA-256 mismatch"):
            self.normalize()

    def capture_report(self,doc):
        pin=self.write("normalized.json",doc)
        idx=dict(schema="gg-core-m34-m35-index-v1",plan_sha256=self.psha,
                 records={self.cell["id"]:dict(file="normalized.json",sha256=pin)})
        result=gate.screen(self.plan,idx,self.root,self.psha)
        self.assertFalse(result["release_authorized"])
        return result["cells"][self.cell["id"]]

    def test_screen_rejects_changed_attachment_after_normalization(self):
        self.supplement()
        doc=self.normalize()
        (self.root/"native.json").write_text("changed")
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("evidence SHA-256 mismatch",r["reasons"])

    def test_screen_rejects_missing_attachment_after_normalization(self):
        self.supplement()
        doc=self.normalize()
        (self.root/"native.json").unlink()
        self.assertEqual(self.capture_report(doc)["status"],"INVALID")

    def test_repin_of_altered_normalized_metrics_is_not_replay(self):
        self.supplement()
        doc=self.normalize()
        # Only the normalized receipt/index get re-pinned. All original inputs
        # remain byte-identical, including the actual functional attachment.
        doc["waves"][0]["requests"][0]["native_ttft_ns"] += 1
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("normalized receipt does not replay from pinned inputs",r["reasons"])

    def test_repin_of_fabricated_functional_claim_is_not_replay(self):
        doc=self.normalize()
        doc["controls"]["cancel"]="PASS"
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("normalized receipt does not replay from pinned inputs",r["reasons"])

    def test_recognized_capture_cannot_strip_provenance(self):
        doc=self.normalize()
        del doc["capture_provenance"]
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("capture provenance removed",r["reasons"])

    def test_attachment_counts_toward_campaign_raw_bound(self):
        from unittest.mock import patch
        self.supplement()
        doc=self.normalize()
        top_bytes=sum((self.root/ref["file"]).stat().st_size for ref in doc["raw"].values())
        with patch.object(gate,"MAX_TOTAL_RAW",top_bytes):
            r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("raw evidence bundle bound including attachments",r["reasons"])

    def test_exact_replay_with_attachment_retains_native_metric_and_hold(self):
        self.supplement()
        doc=self.normalize()
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"HOLD",r)
        self.assertEqual(r["native_ttft_ns"]["n"],1)
        self.assertEqual(r["native_ttft_ns"]["median"],1000)
        self.assertIn("functional-recovery-not-pass",r["reasons"])

    def test_shared_attachment_is_reread_and_charged_each_occurrence(self):
        from unittest.mock import patch
        self.supplement()
        doc=self.normalize()
        cache={ref["file"]:(ref["sha256"],(self.root/ref["file"]).stat().st_size) for ref in doc["raw"].values()}
        size=(self.root/"native.json").stat().st_size
        attachments,reads={},[0]
        with patch.object(gate,"MAX_TOTAL_RAW",sum(n for _,n in cache.values())+2*size):
            for _ in range(2):
                gate.replay_capture(doc,self.plan,self.psha,self.root,cache,attachments,reads)
            self.assertEqual(reads[0],2*size)
            with self.assertRaisesRegex(ValueError,"raw evidence bundle bound including attachments"):
                gate.replay_capture(doc,self.plan,self.psha,self.root,cache,attachments,reads)

    def test_shared_attachment_digest_or_filename_alias_refused(self):
        self.supplement()
        doc=self.normalize()
        pin=sha256((self.root/"native.json").read_bytes()).hexdigest()
        size=(self.root/"native.json").stat().st_size
        cache={ref["file"]:(ref["sha256"],(self.root/ref["file"]).stat().st_size) for ref in doc["raw"].values()}
        with self.assertRaisesRegex(ValueError,"shared attachment changed"):
            gate.replay_capture(doc,self.plan,self.psha,self.root,cache,{"native.json":("f"*64,size)},[size])
        with self.assertRaisesRegex(ValueError,"attachment content duplicated under another name"):
            gate.replay_capture(doc,self.plan,self.psha,self.root,cache,{"alias.json":(pin,size)},[size])

    def test_screen_rejects_duplicate_attachment_even_with_repinned_supplement(self):
        self.supplement()
        doc=self.normalize()
        self.fn["attachments"].append(self.fn["attachments"][0].copy())
        doc["raw"]["functional_evidence"]["sha256"]=self.write("functional.json",self.fn)
        r=self.capture_report(doc)
        self.assertEqual(r["status"],"INVALID",r)
        self.assertIn("reused attachment",r["reasons"])

    def test_attachment_cannot_reuse_top_level_raw_name(self):
        self.supplement()
        doc=self.normalize()
        pin=sha256((self.root/"native.json").read_bytes()).hexdigest()
        # Another cell already consumed these exact bytes as its own raw evidence.
        cache={ref["file"]:(ref["sha256"],(self.root/ref["file"]).stat().st_size) for ref in doc["raw"].values()}
        cache["legacy.raw"]=(pin,(self.root/"native.json").stat().st_size)
        with self.assertRaisesRegex(ValueError,"attachment reused as invocation evidence"):
            gate.replay_capture(doc,self.plan,self.psha,self.root,cache,{},[0])

    def test_warmup_pass_requires_original_attachment(self):
        self.supplement();self.fn["warmup_evidence"]="PASS"
        with self.assertRaisesRegex(ValueError,"warmup source attachment missing"):
            self.normalize()

    def test_cli_template_and_exclusive_output(self):
        args=["--plan",str(self.root/"plan.json"),"--plan-sha256",self.psha,"--bundle",str(self.root),
              "--producer","producer.json","--producer-sha256",self.prod_sha,"--host","host.json",
              "--host-sha256",self.host_sha]
        with redirect_stdout(StringIO()) as out:
            self.assertEqual(norm.main(args+["--make-functional-template"]),0)
        self.assertEqual(json.loads(out.getvalue())["loaded_model_identity"],"NOT_RUN")
        fsha=self.write("functional.json",self.fn)
        args+=["--functional","functional.json","--functional-sha256",fsha,"--output","normalized.json"]
        with redirect_stdout(StringIO()):
            self.assertEqual(norm.main(args),0)
        before=(self.root/"normalized.json").read_bytes()
        with redirect_stderr(StringIO()):
            self.assertEqual(norm.main(args),1)
        self.assertEqual(before,(self.root/"normalized.json").read_bytes())


if __name__=="__main__":
    unittest.main()
