"""Model-free tests of the exact nonce/QPC/native timing join, never native runs."""
from copy import deepcopy
from contextlib import redirect_stdout, redirect_stderr
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest

import performance_campaign as gate
import performance_campaign_normalize as norm
import performance_capture_core as core
import performance_native_trace as native
from test_performance_campaign import fixture, build_record
from test_performance_capture import FakeClient, Clock, settings


def envelope(fields, timestamp="  5.000000000s", target=native.TARGET):
    return {"timestamp":timestamp,"level":"INFO","fields":fields,"target":target}


class NativeTraceTests(unittest.TestCase):
    def setUp(self):
        t=tempfile.TemporaryDirectory();self.addCleanup(t.cleanup);self.root=Path(t.name)
        self.plan=fixture();self.psha=self.write("plan.json",self.plan)
        self.cell=next(c for c in self.plan["cells"] if c["id"]=="G1-cpu-auto-4")
        self.case=next(c for c in self.plan["cases"] if c["id"]==self.cell["case"])
        doc=build_record(self.plan,self.cell,self.root)
        self.producer=dict(schema="gg-core-m34-m35-capture-v2",capture_nonce="1"*32,
            plan_sha256=self.psha,binding=doc["binding"],daemon_pid=51,warmup=doc["warmup"],
            warmup_sha256="d"*64,runtime={"manifest_sha256":self.plan["builds"]["cpu"]["runtime_manifest_sha256"],
                                         "producer":self.plan["source_commit"]},
            version={"commit":self.plan["source_commit"],"version":self.plan["version"],"protocol_version":"V1"},
            abort=None,post_custody=True,waves=[])
        self.host=dict(schema="gg-core-m34-m35-host-capture-v1",plan_sha256=self.psha,binding=doc["binding"],
                       daemon_pid=51,waves=[])
        self.events=[envelope(dict(message="stop trace started",unix_ms=1700000000000,dropped=0),
                              "  0.000000000s"),
                     envelope(dict(message=native.START,schema=1,pid=51,dropped=0),"  1.000000000s")]
        for w in doc["waves"]:
            rows=[]
            for r in w["requests"]:
                rid,wire=core.request_ids(self.cell,w["wave"],r["slot"],self.producer["capture_nonce"])
                rows.append(dict(slot=r["slot"],id=rid,wire_id=wire,start_qpc=r["start_qpc"],end_qpc=r["end_qpc"],
                    first_text_qpc=r["first_text_qpc"],outcome="ok",failure_code=None,accepted_tokens=16,
                    completion_tokens=4,finish_reason="length",visible_chars=15))
                self.events.append(envelope(dict(message=native.TIMING,schema=1,pid=51,request_id=wire,
                    consistent=True,worker_ok=True,worker_elapsed_ns=90_000_000,dropped=0,
                    prompt_tokens=16,prefill_tokens=12,reused_tokens=4,prefill_ns=8_000_000,
                    decode_commits=3,decode_ns=20_000_000,native_ttft_ns=10_000_000+r["slot"],
                    sampled_non_eog=4,completion_tokens=4,terminal_prompt_tokens=16)))
            self.producer["waves"].append(dict(wave=w["wave"],requests=rows))
            self.host["waves"].append(dict(wave=w["wave"],before=w["before"],after=w["after"]))

    @property
    def row(self):
        return self.producer["waves"][0]["requests"][0]

    @property
    def event(self):
        return self.events[2]["fields"]

    def write(self,name,doc):
        raw=json.dumps(doc,sort_keys=True).encode();(self.root/name).write_bytes(raw)
        return sha256(raw).hexdigest()

    def raw(self):
        return ("\n".join(json.dumps(e) for e in self.events)+"\n").encode()

    def make(self,raw=None):
        ps=self.write("producer.json",self.producer);hs=self.write("host.json",self.host)
        raw=self.raw() if raw is None else raw
        (self.root/"daemon.err").write_bytes(raw)
        ts=sha256(raw).hexdigest()
        fn,count=native.build_supplement(self.plan,self.psha,self.producer,ps,self.host,hs,
                                       raw,"daemon.err",ts,self.root)
        return fn,count,ps,hs

    def test_unique_ids_bind_capture_nonce_and_slot(self):
        a=core.request_ids(self.cell,1,1,"1"*32)
        b=core.request_ids(self.cell,1,1,"2"*32)
        c=core.request_ids(self.cell,1,2,"1"*32)
        self.assertEqual(a[0],b[0])
        self.assertEqual(len({a[1],b[1],c[1]}),3)
        self.assertTrue(0<a[1]<2**63)

    def test_actual_mock_capture_uses_distinct_nonce_bound_wire_ids(self):
        cell=deepcopy(self.cell);cell["waves"]=2
        clock=Clock();nonce="3"*32
        waves,hosts,abort=core.capture_waves(cell,self.case,settings(self.case),"synthetic","token",
            lambda timeout:FakeClient("G1"),lambda:{"qpc":clock()},clock,nonce=nonce)
        self.assertIsNone(abort)
        self.assertEqual(len(waves),2)
        self.assertEqual(len(hosts),2)
        observed=set()
        for wave in waves:
            for row in wave["requests"]:
                self.assertEqual((row["id"],row["wire_id"]),
                    core.request_ids(cell,wave["wave"],row["slot"],nonce))
                self.assertEqual(row["outcome"],"ok")
                self.assertNotIn(row["wire_id"],observed)
                observed.add(row["wire_id"])
        self.assertEqual(len(observed),8)

    def test_out_of_order_concurrent_events_join_by_exact_wire_id(self):
        self.events[2:]=reversed(self.events[2:])
        fn,count,ps,hs=self.make()
        self.assertEqual(count,4)
        for row in self.producer["waves"][0]["requests"]:
            r=fn["requests"][row["id"]]
            self.assertEqual(r["native_ttft_ns"],10_000_000+row["slot"])
            self.assertEqual(r["prefill_tokens"],12)
            self.assertEqual(r["decode_commits"],3)
            self.assertEqual(r["quality"],"NOT_RUN")
            self.assertIsNone(r["truncated"])
            self.assertIsNone(r["greedy_prefix_sha256"])
        self.assertEqual(set(fn["controls"].values()),{"NOT_RUN"})
        self.assertEqual(fn["loaded_model_identity"],"NOT_RUN")
        self.assertEqual(fn["device"]["observed_arm"],"unknown")
        self.assertIsNone(fn["memory"]["per_process_vram_peak_bytes"])
        fsha=self.write("functional.json",fn)
        refs={k:dict(file=file,sha256=pin) for k,file,pin in
              (("producer_receipt","producer.json",ps),("host_counters","host.json",hs),
               ("functional_evidence","functional.json",fsha))}
        normalized=norm.normalize(self.plan,self.psha,self.producer,self.host,fn,self.root,refs)
        nsha=self.write("normalized.json",normalized)
        idx=dict(schema="gg-core-m34-m35-index-v1",plan_sha256=self.psha,
                 records={self.cell["id"]:dict(file="normalized.json",sha256=nsha)})
        report=gate.screen(self.plan,idx,self.root,self.psha)
        actual=report["cells"][self.cell["id"]]
        self.assertEqual(actual["status"],"HOLD",actual)
        self.assertEqual(actual["sample_count"],4)
        self.assertNotIn("native-phase-or-ttft-unmeasured",actual["reasons"])
        self.assertFalse(report["release_authorized"])

    def test_stale_capture_nonce_cannot_reuse_trace(self):
        self.producer["capture_nonce"]="2"*32
        with self.assertRaisesRegex(ValueError,"capture request identity"):
            self.make()

    def test_new_capture_ids_do_not_join_prior_trace(self):
        self.producer["capture_nonce"]="2"*32
        for w in self.producer["waves"]:
            for r in w["requests"]:
                r["id"],r["wire_id"]=core.request_ids(self.cell,w["wave"],r["slot"],"2"*32)
        fn,count,*_=self.make()
        self.assertEqual(count,0)
        self.assertEqual(fn["requests"],{})

    def test_missing_native_event_is_not_filled(self):
        self.events.pop(2)
        fn,count,*_=self.make()
        self.assertEqual(count,3)
        self.assertNotIn(self.row["id"],fn["requests"])

    def test_failed_wire_or_worker_not_claimed(self):
        self.row.update(outcome="cancelled",failure_code="cancelled",finish_reason="cancelled")
        self.events[3]["fields"]["worker_ok"]=False
        fn,count,*_=self.make()
        self.assertEqual(count,2)
        self.assertNotIn(self.row["id"],fn["requests"])

    def test_observed_stop_does_not_make_success(self):
        self.event["stop_phase"]="decode"
        fn,count,*_=self.make()
        self.assertEqual(count,3)
        self.assertNotIn(self.row["id"],fn["requests"])

    def test_inconsistent_worker_does_not_make_success(self):
        self.event["consistent"]=False
        fn,count,*_=self.make()
        self.assertEqual(count,3)
        self.assertNotIn(self.row["id"],fn["requests"])

    def test_duplicates_refused_even_when_identical(self):
        self.events.append(deepcopy(self.events[2]))
        with self.assertRaisesRegex(ValueError,"duplicate native request"):
            self.make()

    def test_header_pid_and_event_pid_are_pinned(self):
        self.event["pid"]=52
        with self.assertRaisesRegex(ValueError,"native timing identity"):
            self.make()
        self.event["pid"]=51;self.events[1]["fields"]["pid"]=52
        with self.assertRaisesRegex(ValueError,"foreign trace"):
            self.make()

    def test_header_required_and_one_only(self):
        self.events.insert(2,deepcopy(self.events[1]))
        with self.assertRaisesRegex(ValueError,"duplicate/foreign"):
            self.make()
        self.events=self.events[3:]
        with self.assertRaisesRegex(ValueError,"before startup"):
            self.make()

    def test_daemon_startup_must_be_unique_and_before_performance_header(self):
        first=self.events.pop(0)
        with self.assertRaisesRegex(ValueError,"missing daemon startup"):
            self.make()
        self.events.insert(0,first)
        self.events.append(first)
        with self.assertRaisesRegex(ValueError,"duplicate or invalid daemon startup"):
            self.make()

    def test_dropped_event_refuses_whole_trace(self):
        self.events.insert(2,envelope(dict(message="worker released after stop",dropped=1)))
        with self.assertRaisesRegex(ValueError,"dropped observations"):
            self.make()

    def test_wrong_target_and_truncated_or_duplicate_json_refused(self):
        self.events[2]["target"]="not-the-daemon"
        with self.assertRaisesRegex(ValueError,"target mismatch"):
            self.make()
        self.events[2]["target"]=native.TARGET
        with self.assertRaisesRegex(ValueError,"unterminated"):
            self.make(self.raw()[:-1])
        with self.assertRaisesRegex(ValueError,"duplicate trace JSON key"):
            self.make(self.raw().replace(b'"pid": 51',b'"pid": 51, "pid": 51',1))

    def test_prefill_token_arithmetic_and_exact_terminal_agreement(self):
        self.event["reused_tokens"]=5
        with self.assertRaisesRegex(ValueError,"prefill/reuse"):
            self.make()
        self.event["reused_tokens"]=4
        self.row["accepted_tokens"]=17
        with self.assertRaisesRegex(ValueError,"terminal token counts"):
            self.make()

    def test_decode_commit_counts_reconcile_with_finish_reason(self):
        self.event["decode_commits"]=4
        with self.assertRaisesRegex(ValueError,"finish reason"):
            self.make()
        self.row["finish_reason"]="stop"
        fn,count,*_=self.make()
        self.assertEqual(count,4)
        self.assertEqual(fn["requests"][self.row["id"]]["decode_commits"],4)

    def test_bad_phase_total_or_first_sample_rejected(self):
        self.event["native_ttft_ns"]=7_000_000
        with self.assertRaisesRegex(ValueError,"predates prefill"):
            self.make()
        self.event["native_ttft_ns"]=10_000_000
        self.event["decode_ns"]=85_000_000
        with self.assertRaisesRegex(ValueError,"phases exceed"):
            self.make()

    def test_worker_window_must_fit_client_interval(self):
        self.event["worker_elapsed_ns"]=201_000_000
        with self.assertRaisesRegex(ValueError,"exceeds client"):
            self.make()

    def test_incomplete_native_phase_tuple_is_refused(self):
        del self.event["prefill_tokens"]
        with self.assertRaisesRegex(ValueError,"partial native prefill"):
            self.make()

    def test_trace_worker_cannot_predate_startup(self):
        self.events[2]["timestamp"]="  1.000000001s"
        with self.assertRaisesRegex(ValueError,"predates trace startup"):
            self.make()

    def test_plain_stderr_and_unrelated_finite_stop_event_do_not_supply_measurements(self):
        self.events.insert(2,envelope(dict(message="backend stop observed",dropped=0,last_decode_ms=0.125)))
        fn,count,*_=self.make(b"ordinary llama diagnostic\n"+self.raw())
        self.assertEqual(count,4)
        self.assertEqual(fn["requests"][self.row["id"]]["native_ttft_ns"],10_000_001)

    def test_invalid_host_clock_rejects_join(self):
        self.host["waves"][0]["after"]["qpcFrequency"]=1001
        with self.assertRaisesRegex(ValueError,"invalid client QPC"):
            self.make()

    def test_zero_nanoseconds_is_unknown_not_invented(self):
        self.event.update(prefill_ns=0,decode_ns=0)
        fn,count,*_=self.make()
        self.assertEqual(count,4)
        self.assertIsNone(fn["requests"][self.row["id"]]["decode_ns"])
        self.assertIsNone(fn["requests"][self.row["id"]]["prefill_ns"])

    def test_legacy_sequential_receipts_cannot_join(self):
        self.producer["schema"]="gg-core-m34-m35-capture-v1"
        del self.producer["capture_nonce"]
        with self.assertRaisesRegex(ValueError,"V2 unique"):
            self.make()

    def test_cli_exact_pins_and_no_clobber(self):
        _,_,ps,hs=self.make()
        trace_sha=sha256(self.raw()).hexdigest()
        args=["--plan",str(self.root/"plan.json"),"--plan-sha256",self.psha,"--bundle",str(self.root),
             "--producer","producer.json","--producer-sha256",ps,"--host","host.json","--host-sha256",hs,
             "--trace","daemon.err","--trace-sha256",trace_sha,"--output","functional.json"]
        with redirect_stdout(StringIO()) as out:
            self.assertEqual(native.main(args),0)
        result=json.loads(out.getvalue())
        self.assertEqual(result["matched_requests"],4)
        self.assertFalse(result["evidence_attested"])
        saved=(self.root/"functional.json").read_bytes()
        with redirect_stderr(StringIO()):
            self.assertEqual(native.main(args),1)
            (self.root/"daemon.err").write_bytes(b"changed")
            args[-1]="fresh.json"
            self.assertEqual(native.main(args),1)
        self.assertFalse((self.root/"fresh.json").exists())
        self.assertEqual((self.root/"functional.json").read_bytes(),saved)


class StopWireTests(unittest.TestCase):
    def test_exact_finish_reason_not_error_text(self):
        self.assertEqual(core.wire_failure({"finish_reason":"cancelled","error":"private"}),
                         ("cancelled","cancelled"))
        self.assertEqual(core.wire_failure({"finish_reason":"deadline","error":"private"}),
                         ("deadline","deadline_exceeded"))
        self.assertEqual(core.wire_failure({"error":"cancelled"}),("refused","daemon-error"))
        with self.assertRaisesRegex(ValueError,"conflicting wire"):
            core.wire_failure({"finish_reason":"cancelled","error_code":"deadline_exceeded"})

    def test_abort_terminal_has_no_completion_counts(self):
        class StopClient(FakeClient):
            def receive(self,deadline):
                if self.msg["type"]=="handshake":
                    return super().receive(deadline)
                return dict(type="stream_chunk",request_id=self.msg["request_id"],token=0,
                            is_final=True,error="private",finish_reason="deadline")
        case=next(c for c in fixture()["cases"] if c["id"]=="G1")
        row=core.sample(StopClient(),case,settings(case),"synthetic",7,1,"req-test",Clock(),1)
        self.assertEqual(row["outcome"],"deadline")
        self.assertEqual(row["finish_reason"],"deadline")
        self.assertIsNone(row["completion_tokens"])
        self.assertNotIn("private",json.dumps(row))


if __name__=="__main__":
    unittest.main()
