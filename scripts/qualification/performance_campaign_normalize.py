"""Read-only capture normalization; separately pinned supplements, no inferred metrics."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import sys

from performance_campaign import (MAX_RAW,MAX_TOTAL_RAW,binding,digest,pinned,plan_check,
                                  safe_path,same,strict)
from performance_campaign_metrics import fields,integer,label,require
from performance_capture_core import request_ids

VERDICTS={"PASS","FAIL","NOT_RUN"}
CONTROLS=("auth_refusal","cancel","deadline","unload_reload","recovery")
SECURITY=("auth","sandbox","ingress","egress","offline")
MEMORY=("peak_rss_bytes","peak_private_bytes","per_process_vram_peak_bytes","rss_reclaimed_bytes",
        "vram_reclaimed_bytes","load_ns","unload_ns")
ANCHORS=("id","slot","wire_id","start_qpc","end_qpc")


def capture_inputs(plan,plan_sha,producer,host):
    cases,cells=plan_check(plan)
    base="schema plan_sha256 binding daemon_pid warmup warmup_sha256 runtime version waves abort post_custody"
    require(isinstance(producer,dict),"producer fields")
    v2=producer.get("schema")=="gg-core-m34-m35-capture-v2"
    fields(producer,base+(" capture_nonce" if v2 else ""),"producer fields")
    if v2:
        nonce=producer["capture_nonce"]
        require(isinstance(nonce,str) and len(nonce)==32 and
                all(c in "0123456789abcdef" for c in nonce),"capture nonce")
    fields(host,"schema plan_sha256 binding daemon_pid waves","host fields")
    require(producer["schema"] in {"gg-core-m34-m35-capture-v1","gg-core-m34-m35-capture-v2"} and
            host["schema"]=="gg-core-m34-m35-host-capture-v1" and
            producer["plan_sha256"]==host["plan_sha256"]==plan_sha and
            same(producer["binding"],host["binding"]),"capture binding mismatch")
    require(integer(producer["daemon_pid"],1) and same(producer["daemon_pid"],host["daemon_pid"])
            and digest(producer["warmup_sha256"]) and type(producer["post_custody"]) is bool
            and (producer["abort"] is None or label(producer["abort"])),"capture identity")
    cid=producer["binding"]["cell"]["id"]
    require(cid in cells,"unknown cell")
    cell=cells[cid]
    case=cases[cell["case"]]
    require(same(producer["binding"],binding(plan,case,cell)),"plan binding mismatch")
    rv=producer["runtime"]
    require(isinstance(rv,dict) and rv.get("manifest_sha256")==plan["builds"][cell["arm"]]["runtime_manifest_sha256"]
            and rv.get("producer")==plan["source_commit"] and
            same(producer["version"],{"version":plan["version"],"commit":plan["source_commit"],"protocol_version":"V1"}),
            "producer package/version binding")
    require(isinstance(producer["waves"],list) and isinstance(host["waves"],list) and
            len(producer["waves"])==len(host["waves"])<=cell["waves"],"capture wave roster")
    return case,cell


def template(plan_sha,producer,producer_sha,host_sha):
    """An explicit empty supplement: no source observation is converted into a claim."""
    return dict(schema="gg-core-m34-m35-functional-v1",plan_sha256=plan_sha,binding=producer["binding"],
                daemon_pid=producer["daemon_pid"],producer_sha256=producer_sha,host_sha256=host_sha,
                attachments=[],loaded_model_identity="NOT_RUN",warmup_evidence="NOT_RUN",
                resolved_threads=None,host_attestation={"idle_physical_host":None,"no_build_download_vm_game":None},
                security={k:None for k in SECURITY},controls={k:"NOT_RUN" for k in CONTROLS},
                device={"observed_arm":"unknown","offloaded_layers":None,"device_sha256":None},
                memory={k:None for k in MEMORY},requests={})


def supplemental(plan_sha,producer,producer_sha,host_sha,fn,bundle,attachment_reader=None):
    fields(fn,"schema plan_sha256 binding daemon_pid producer_sha256 host_sha256 attachments "
              "loaded_model_identity warmup_evidence resolved_threads host_attestation security controls device memory requests",
           "functional fields")
    require(fn["schema"]=="gg-core-m34-m35-functional-v1" and fn["plan_sha256"]==plan_sha and
            same(fn["binding"],producer["binding"]) and same(fn["daemon_pid"],producer["daemon_pid"])
            and fn["producer_sha256"]==producer_sha and fn["host_sha256"]==host_sha,"functional receipt binding mismatch")
    require(isinstance(fn["attachments"],list) and len(fn["attachments"])<=128,"attachments roster")
    pins,names,total=set(),set(),0
    for ref in fn["attachments"]:
        fields(ref,"file sha256","attachment fields")
        path=safe_path(bundle,ref["file"])
        require(path.name not in names and ref["sha256"] not in pins and
                ref["sha256"] not in {producer_sha,host_sha},"reused attachment")
        limit=min(MAX_RAW,MAX_TOTAL_RAW-total)
        size=(pinned(path,ref["sha256"],limit,retain=False) if attachment_reader is None
              else attachment_reader(path,ref["sha256"],limit))
        total+=size
        pins.add(ref["sha256"])
        names.add(path.name)
    empty=template(plan_sha,producer,producer_sha,host_sha)
    top=("loaded_model_identity","warmup_evidence","resolved_threads","host_attestation","security","controls","device","memory")
    require(bool(pins) or all(same(fn[k],empty[k]) for k in top),"functional claims without verified attachment")
    if fn["warmup_evidence"]=="PASS":
        require(producer["warmup_sha256"] in pins,"warmup source attachment missing")
    require(isinstance(fn["requests"],dict),"supplemental requests")
    return pins


def normalize(plan,plan_sha,producer,host,fn,bundle,refs,attachment_reader=None):
    case,cell=capture_inputs(plan,plan_sha,producer,host)
    pins=supplemental(plan_sha,producer,refs["producer_receipt"]["sha256"],
                      refs["host_counters"]["sha256"],fn,bundle,attachment_reader)
    seen=set()
    wire_seen=set()
    normalized=[]
    for n,(pw,hw) in enumerate(zip(producer["waves"],host["waves"]),1):
        fields(pw,"wave requests","producer wave")
        fields(hw,"wave before after","host wave")
        require(integer(pw["wave"],1) and pw["wave"]==hw["wave"]==n and
                isinstance(pw["requests"],list) and len(pw["requests"])<=cell["concurrency"],"wave identity")
        for x in (hw["before"],hw["after"]):
            # Invalid/partial snapshots must stay null/invalid; do not substitute.
            if isinstance(x,dict):
                rows=x.get("processes")
                require(isinstance(rows,list) and
                        [r.get("pid") for r in rows if isinstance(r,dict) and r.get("role")=="daemon"]
                        ==[producer["daemon_pid"]],"sampled daemon mismatch")
        requests=[]
        for r in pw["requests"]:
            fields(r,"slot id wire_id start_qpc end_qpc first_text_qpc outcome failure_code accepted_tokens "
                     "completion_tokens finish_reason visible_chars","producer request")
            rid=r["id"]
            require(label(rid) and rid not in seen and integer(r["slot"],1,cell["concurrency"]) and
                    integer(r["wire_id"],1) and r["wire_id"] not in wire_seen,"capture request identity")
            expected_id,expected_wire=request_ids(cell,n,r["slot"],producer.get("capture_nonce"))
            require(r["wire_id"]==expected_wire and
                    ("capture_nonce" not in producer or rid==expected_id),"capture request identity")
            seen.add(rid)
            wire_seen.add(r["wire_id"])
            base={k:r[k] for k in ("slot","id","start_qpc","end_qpc","first_text_qpc","outcome",
                                    "failure_code","accepted_tokens","completion_tokens")}
            base.update(quality="NOT_RUN",truncated=None,native_method="unmeasured",
                        native_ttft_ns=None,prefill_ns=None,decode_ns=None,prefill_tokens=None,
                        decode_commits=None,greedy_prefix_sha256=None)
            if rid in fn["requests"]:
                s=fn["requests"][rid]
                fields(s,"anchor evidence_sha256 quality truncated accepted_tokens completion_tokens native_method "
                         "native_ttft_ns prefill_ns decode_ns prefill_tokens decode_commits greedy_prefix_sha256",
                       "request supplement fields")
                require(same(s["anchor"],{k:r[k] for k in ANCHORS}) and s["evidence_sha256"] in pins,
                        "supplement request anchor/evidence mismatch")
                for k in ("accepted_tokens","completion_tokens"):
                    if r[k] is not None:
                        require(s[k] is None or same(s[k],r[k]),"supplement overwrites wire token count")
                    elif s[k] is not None:
                        base[k]=s[k]
                for k in ("quality","truncated","native_method","native_ttft_ns","prefill_ns","decode_ns",
                          "prefill_tokens","decode_commits","greedy_prefix_sha256"):
                    base[k]=s[k]
            requests.append(base)
        normalized.append(dict(wave=n,before=hw["before"],after=hw["after"],requests=requests,
                               start_state=cell["mode"],reload_ns=None))
    require(set(fn["requests"])<=seen,"supplement for uncaptured request")
    # Raw files remain immutable; the existing screen checks all fields and durations.
    return dict(schema="gg-core-m34-m35-record-v1",binding=producer["binding"],warmup=producer["warmup"],
                host_attestation=fn["host_attestation"],security=fn["security"],controls=fn["controls"],
                device=fn["device"],memory=fn["memory"],resolved_threads=fn["resolved_threads"],
                capture_provenance=dict(abort=producer["abort"],post_custody=producer["post_custody"],
                                        loaded_model_identity=fn["loaded_model_identity"],
                                        warmup_evidence=fn["warmup_evidence"]),
                raw=refs,waves=normalized)


def main(argv=None):
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("plan","bundle"):
        p.add_argument("--"+key,type=Path,required=True)
    for key in ("plan-sha256","producer","producer-sha256","host","host-sha256"):
        p.add_argument("--"+key,required=True)
    p.add_argument("--functional")
    p.add_argument("--functional-sha256")
    p.add_argument("--output")
    p.add_argument("--make-functional-template",action="store_true")
    a=p.parse_args(argv)
    try:
        require(a.bundle.is_dir() and not a.bundle.is_symlink(),"invalid bundle directory")
        plan=strict(pinned(a.plan,a.plan_sha256))
        producer=strict(pinned(safe_path(a.bundle,a.producer),a.producer_sha256))
        host=strict(pinned(safe_path(a.bundle,a.host),a.host_sha256))
        capture_inputs(plan,a.plan_sha256,producer,host)
        if a.make_functional_template:
            require(not any((a.functional,a.functional_sha256,a.output)),"template mode is stdout-only")
            print(json.dumps(template(a.plan_sha256,producer,a.producer_sha256,a.host_sha256),
                             sort_keys=True,allow_nan=False))
            return 0
        require(all((a.functional,a.functional_sha256,a.output)),"functional pin and fresh output required")
        refs={"producer_receipt":dict(file=a.producer,sha256=a.producer_sha256),
              "host_counters":dict(file=a.host,sha256=a.host_sha256),
              "functional_evidence":dict(file=a.functional,sha256=a.functional_sha256)}
        require(len({v["file"] for v in refs.values()})==3 and
                len({v["sha256"] for v in refs.values()})==3,"distinct capture files required")
        fn=strict(pinned(safe_path(a.bundle,a.functional),a.functional_sha256))
        doc=normalize(plan,a.plan_sha256,producer,host,fn,a.bundle,refs)
        raw=(json.dumps(doc,sort_keys=True,allow_nan=False)+"\n").encode()
        with safe_path(a.bundle,a.output).open("xb") as f:
            f.write(raw)
        print(json.dumps({"file":a.output,"sha256":sha256(raw).hexdigest(),
                          "status":"NORMALIZED_ONLY","evidence_attested":False,"release_authorized":False}))
        return 0
    except (ValueError,OSError,TypeError,KeyError,UnicodeError,RecursionError,OverflowError):
        print("NORMALIZATION REFUSED: inspect pinned receipt identities",file=sys.stderr)
        return 1


if __name__=="__main__":
    raise SystemExit(main())
