"""Deterministic offline controls for the #321 custody and normalization gate."""
import contextlib
import copy
import io
from pathlib import Path
import tempfile
import unittest

import paired_custody as c
import panel


def fixture(n=3, reps=2):
    p = panel.build(n,20)
    digest = c.hash_bytes
    profile = {k:digest(k.encode()) for k in c.PROFILE if k.endswith("_sha256")}
    profile.update(schema="gg-core-321-profile-v1",classification="SYNTHETIC",source_commit="a"*40,
                   context_limit=4096,output_limit=8,admission_slots=1,reps=reps,
                   accepted_counts={case["case_sha256"]:{"full":400,"selected":80} for case in p["cases"]})
    ps, fs = digest(c.canonical(p)), digest(c.canonical(profile))
    plan = c.create_plan(p,ps,profile,fs)
    plan_sha = digest(c.canonical(plan))
    expected = {case["case_sha256"]:case["expected"] for case in p["cases"]}
    captures = []
    for i, cell in enumerate(plan["schedule"]):
        tag = cell["tag"]
        text = str(expected[cell["case_sha256"]])
        start = (i+1)*1000000000
        terminal = "gg-core-stream:"+tag+":"+c.canonical(dict(prompt_tokens=cell["expected_prompt_tokens"],
                                                              completion_tokens=2,finish_reason="stop")).decode()
        captures.append(dict(tag=tag,message_sha256=cell["message_sha256"],profile_sha256=fs,cache=cell["cache"],
            cache_evidence_sha256=digest((tag+"cache").encode()),start_ns=start,first_byte_ns=start+100000000,
            end_ns=start+200000000,exit_code=0,terminal_lines=[terminal],stdout_text=text,
            stdout_sha256=digest(text.encode()),truncated=False,prefill_before_ns=100000000,
            prefill_after_ns=150000000,phase_serial_attested=True,phase_evidence_sha256=digest((tag+"phase").encode()),
            peak_working_set_bytes=1024**3,peak_sample_sha256=digest((tag+"peak").encode()),failure_code=None))
    return p,ps,profile,fs,plan,plan_sha,dict(schema="gg-core-321-captures-v1",plan_sha256=plan_sha,captures=captures)


class CustodyTests(unittest.TestCase):
    def setUp(self):
        self.inputs = fixture()

    def check(self):
        return c.check(*self.inputs)

    @property
    def cap(self):
        return self.inputs[-1]["captures"][0]

    def test_complete_synthetic(self):
        result = self.check()
        self.assertTrue(result["metadata_complete"])
        self.assertEqual(result["status"],"HOLD")
        self.assertEqual(result["classification"],"SYNTHETIC")
        self.assertFalse(result["evidence_attested"])
        self.assertFalse(result["release_authorized"])
        self.assertEqual(result["native_ttft"],"NOT_OBSERVED")
        self.assertEqual(result["external_comparator"],"NOT_RUN")
        self.assertEqual(len(result["capture_flags"]),24)
        paired=result["paired"]["full_vs_selected"]["cold"]["prompt_tokens"]
        self.assertEqual(paired["matched_repetitions"],6)
        self.assertEqual(paired["median_full_minus_selected"],320)
        self.assertEqual(result["paired"]["cells"]["full/cold"]["median_prefill_ms"],50.0)

    def test_panel_question_or_expected_tamper(self):
        p,ps,profile,fs,*_=self.inputs
        p["cases"][0]["expected"]+=1
        with self.assertRaisesRegex(ValueError,"synthetic panel identity"):
            c.create_plan(p,ps,profile,fs)

    def test_plan_tamper(self):
        self.inputs[4]["schedule"][0]["rep"]=77
        with self.assertRaisesRegex(ValueError,"plan differs"):
            self.check()

    def test_schedule_counterbalances(self):
        plan=self.inputs[4]["schedule"]
        self.assertEqual([x["arm"] for x in plan[:8]],["full","full","selected","selected","selected","selected","full","full"])

    def test_missing_case_counts(self):
        p,ps,profile,fs,*_=self.inputs
        profile["accepted_counts"].pop(next(iter(profile["accepted_counts"])))
        with self.assertRaisesRegex(ValueError,"tokenizer case"):
            c.create_plan(p,ps,profile,fs)

    def test_overflow_retained_as_blocked(self):
        p,ps,profile,fs,*_=self.inputs
        profile["accepted_counts"][p["cases"][0]["case_sha256"]]["full"]=4096
        plan=c.create_plan(p,ps,profile,fs)
        self.assertEqual(plan["blocked"][0]["reason"],"context-overflow")
        self.assertEqual(len(plan["schedule"]),24)

    def test_wrong_tag_and_duplicate_terminal(self):
        for lines in (["gg-core-stream:"+ "a"*32 + ":{}"],self.cap["terminal_lines"]*2):
            original=self.cap["terminal_lines"]
            self.cap["terminal_lines"]=lines
            with self.assertRaises(ValueError):
                self.check()
            self.cap["terminal_lines"]=original

    def test_stdout_tamper(self):
        self.cap["stdout_text"]="1 or 2"
        with self.assertRaisesRegex(ValueError,"stdout mismatch"):
            self.check()

    def test_message_profile_and_cache_pins(self):
        for key,value in (("message_sha256","0"*64),("profile_sha256","0"*64),("cache","bad")):
            old=self.cap[key]; self.cap[key]=value
            with self.assertRaisesRegex(ValueError,"request/profile/cache"):
                self.check()
            self.cap[key]=old

    def test_token_named_truncation_is_error(self):
        self.cap["truncated"]=True
        res=self.check()
        self.assertIn("accepted-context-mismatch-or-truncation",res["capture_flags"][self.cap["tag"]])
        self.assertEqual(res["paired"]["cells"]["full/cold"]["errors"],1)

    def test_actual_accepted_token_mismatch(self):
        self.cap["terminal_lines"]=[self.cap["terminal_lines"][0].replace('"prompt_tokens":400','"prompt_tokens":80')]
        res=self.check()
        self.assertEqual(res["paired"]["cells"]["full/cold"]["errors"],1)

    def test_failure_retained_not_correct(self):
        self.cap.update(exit_code=1,failure_code="cancelled",terminal_lines=[])
        res=self.check()
        self.assertEqual(res["paired"]["cells"]["full/cold"]["finish_counts"]["cancelled"],1)
        self.assertEqual(res["paired"]["cells"]["full/cold"]["correct_cases"],2)

    def test_missing_captures_visible(self):
        self.inputs[-1]["captures"].pop(0)
        res=self.check()
        self.assertFalse(res["metadata_complete"])
        self.assertEqual(len(res["missing_tags"]),1)
        self.assertEqual(res["paired"]["full_vs_selected"]["cold"]["accuracy"]["unmatched_cases"],1)

    def test_duplicate_or_reordered_capture(self):
        rows=self.inputs[-1]["captures"]
        rows.insert(1,copy.deepcopy(rows[0]))
        with self.assertRaisesRegex(ValueError,"duplicate capture"):
            self.check()
        rows.pop(1)
        rows[0],rows[1]=rows[1],rows[0]
        with self.assertRaisesRegex(ValueError,"ordering"):
            self.check()

    def test_serial_clock(self):
        self.inputs[-1]["captures"][1]["start_ns"]=self.cap["start_ns"]
        with self.assertRaisesRegex(ValueError,"serial attribution"):
            self.check()

    def test_unmeasured_metrics_stay_null(self):
        for capture in self.inputs[-1]["captures"]:
            capture.update(prefill_before_ns=None,prefill_after_ns=None,phase_serial_attested=False,phase_evidence_sha256=None,
                           peak_working_set_bytes=None,peak_sample_sha256=None)
        result=self.check()
        self.assertIsNone(result["paired"]["cells"]["full/cold"]["median_prefill_ms"])
        self.assertIsNone(result["paired"]["cells"]["full/cold"]["median_peak_working_set_mib"])
        self.assertIn("native-prefill-unmeasured",result["capture_flags"][self.cap["tag"]])

    def test_regressed_phase_and_absurd_client_clock(self):
        self.cap["prefill_after_ns"]=0
        with self.assertRaisesRegex(ValueError,"regressed native"):
            self.check()
        self.cap["prefill_after_ns"]=150000000
        self.cap["first_byte_ns"]=self.cap["end_ns"]+1
        with self.assertRaisesRegex(ValueError,"client clock"):
            self.check()

    def test_cache_evidence_reuse(self):
        self.inputs[-1]["captures"][1]["cache_evidence_sha256"]=self.cap["cache_evidence_sha256"]
        with self.assertRaisesRegex(ValueError,"cache evidence reused"):
            self.check()

    def test_exact_json_and_pins(self):
        for raw in (b'{"a":1,"a":2}',b'{"a":NaN}',b'{"a":1.5}'):
            with self.assertRaises(ValueError): c.exact_json(raw)
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/"input"; p.write_bytes(b"{}")
            with self.assertRaisesRegex(ValueError,"digest mismatch"): c.pinned(p,"0"*64)

    def test_cli_plan_and_check(self):
        p,ps,f,fs,plan,cs,bundle=self.inputs
        with tempfile.TemporaryDirectory() as d:
            root=Path(d)
            for name,obj in (("panel",p),("profile",f),("plan",plan),("captures",bundle)):
                (root/name).write_bytes(c.canonical(obj))
            args=["--panel",str(root/"panel"),"--panel-sha256",ps,"--profile",str(root/"profile"),"--profile-sha256",fs]
            with contextlib.redirect_stdout(io.StringIO()) as stream:
                self.assertEqual(c.main(["plan"]+args),0)
                self.assertEqual(c.exact_json(stream.getvalue()),plan)
            args+=["--plan",str(root/"plan"),"--plan-sha256",cs,"--captures",str(root/"captures"),
                   "--captures-sha256",c.hash_bytes(c.canonical(bundle))]
            with contextlib.redirect_stdout(io.StringIO()) as stream:
                self.assertEqual(c.main(["check"]+args),0)
                self.assertIn('"status": "HOLD"',stream.getvalue())


if __name__ == "__main__":
    unittest.main()
