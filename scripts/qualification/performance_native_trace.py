"""Join the opt-in daemon host-native timing trace to an exact V2 IPC capture.
Read-only raw inputs; never launches inference, estimates a missing phase,
claims physical GPU timing, or attests quality/security/acceptance.
"""
import argparse
from decimal import Decimal
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import sys

from performance_campaign import MAX_RAW, pinned, safe_path, strict
from performance_campaign_metrics import fields, integer, require
from performance_campaign_normalize import ANCHORS, capture_inputs, normalize, template

TARGET="gg_core::stop"
START="performance trace started"
TIMING="native request timing"
MANDATORY=set("message schema pid request_id consistent worker_ok worker_elapsed_ns sampled_non_eog dropped".split())
OPTIONAL=set("prompt_tokens prefill_tokens reused_tokens prefill_ns decode_commits decode_ns native_ttft_ns completion_tokens terminal_prompt_tokens stop_phase".split())
MAX_LINES=500000
MAX_LINE_BYTES=65536


def raw_event(line):
    # Other stop-trace events legitimately include fractional milliseconds.
    # Parse strictly without applying their floats to any native measurement.
    def unique(pairs):
        out={}
        for k,v in pairs:
            require(k not in out,"duplicate trace JSON key")
            out[k]=v
        return out
    def finite(v):
        value=float(v)
        require(math.isfinite(value),"nonfinite trace value")
        return value
    def invalid(_):
        raise ValueError("nonfinite trace constant")
    return json.loads(line,object_pairs_hook=unique,parse_float=finite,parse_constant=invalid)


def uptime_ns(value):
    require(isinstance(value,str) and re.fullmatch(r"\s*[0-9]{1,12}(?:\.[0-9]{1,9})?s",value),
            "invalid trace uptime")
    return int(Decimal(value.strip()[:-1])*10**9)


def timing(event,pid):
    require(MANDATORY<=set(event)<=MANDATORY|OPTIONAL,"native timing fields")
    require(event["message"]==TIMING and integer(event["schema"],1,1)
            and integer(event["pid"],1,2**32-1) and event["pid"]==pid
            and integer(event["request_id"],1) and type(event["consistent"]) is bool
            and type(event["worker_ok"]) is bool and integer(event["worker_elapsed_ns"])
            and integer(event["sampled_non_eog"]) and integer(event["dropped"],0,0),
            "native timing identity")
    e={**{k:None for k in OPTIONAL},**event}
    require(all(e[k] is None or integer(e[k]) for k in OPTIONAL-{"stop_phase"}),
            "invalid native duration/count")
    require(e["stop_phase"] in {None,"setup","prefill","decode"},"invalid native stop phase")
    p=(e["prompt_tokens"],e["prefill_tokens"],e["reused_tokens"],e["prefill_ns"])
    d=(e["decode_commits"],e["decode_ns"])
    require(all(x is None for x in p) or all(x is not None for x in p),"partial native prefill tuple")
    require(all(x is None for x in d) or all(x is not None for x in d),"partial native decode tuple")
    if p[0] is not None:
        require(p[0]==p[1]+p[2],"prefill/reuse count disagreement")
    if d[0] is not None:
        require(d[0]<=e["sampled_non_eog"] and (d[0]!=0 or d[1]==0),"decode commit count disagreement")
    require((e["native_ttft_ns"] is None)==(e["sampled_non_eog"]==0),"first native sample disagreement")
    for k in ("native_ttft_ns","prefill_ns","decode_ns"):
        require(e[k] is None or e[k]<=e["worker_elapsed_ns"],"native phase exceeds worker window")
    require((e["prefill_ns"] or 0)+(e["decode_ns"] or 0)<=e["worker_elapsed_ns"],
            "native phases exceed worker window")
    if e["native_ttft_ns"] is not None and e["prefill_ns"] is not None:
        require(e["native_ttft_ns"]>=e["prefill_ns"],"first sample predates prefill completion")
    return e


def parse_trace(raw,pid):
    require(isinstance(raw,bytes) and 0<len(raw)<=MAX_RAW and raw.endswith(b"\n"),
            "missing, oversized, or unterminated daemon trace")
    header=None
    stop_header=None
    timings={}
    lines=0
    for line in raw.splitlines():
        lines+=1
        require(lines<=MAX_LINES and len(line)<=MAX_LINE_BYTES,"daemon trace line bound")
        # llama.cpp may write ordinary stderr lines. Only JSON-shaped lines
        # enter the parser; malformed/duplicate JSON is never silently skipped.
        if not line.lstrip().startswith(b"{"):
            continue
        obj=raw_event(line)
        require(isinstance(obj,dict),"invalid trace envelope")
        event=obj.get("fields")
        if not isinstance(event,dict):
            require(obj.get("target")!=TARGET,"invalid daemon trace fields")
            continue
        msg=event.get("message")
        if msg in {START,TIMING}:
            require(obj.get("target")==TARGET and obj.get("level")=="INFO",
                    "native trace target mismatch")
        if obj.get("target")!=TARGET:
            continue
        require(integer(event.get("dropped"),0,0),"daemon trace dropped observations")
        if msg=="stop trace started":
            fields(event,"message unix_ms dropped","stop trace start fields")
            require(stop_header is None and header is None and integer(event["unix_ms"],1),
                    "duplicate or invalid daemon startup")
            stop_header=uptime_ns(obj.get("timestamp"))
        elif msg==START:
            fields(event,"message schema pid dropped","trace start fields")
            require(header is None and not timings and integer(event["schema"],1,1)
                    and integer(event["pid"],1,2**32-1) and event["pid"]==pid
                    and integer(event["dropped"],0,0),"duplicate/foreign trace start")
            header=uptime_ns(obj.get("timestamp"))
            require(stop_header is not None and header>=stop_header,"missing daemon startup")
        elif msg==TIMING:
            require(header is not None,"native trace before startup header")
            e=timing(event,pid)
            require(e["request_id"] not in timings,"duplicate native request ID")
            stamp=uptime_ns(obj.get("timestamp"))
            require(stamp>=header and e["worker_elapsed_ns"]<=stamp-header,
                    "native worker predates trace startup")
            timings[e["request_id"]]=e
    require(header is not None,"missing performance trace startup marker")
    return timings


def client_window(row,hw,cell):
    lo,hi=hw["before"],hw["after"]
    require(isinstance(lo,dict) and isinstance(hi,dict),"missing host QPC bracket")
    f=lo.get("qpcFrequency")
    require(integer(f,1) and type(hi.get("qpcFrequency")) is int and hi["qpcFrequency"]==f
            and integer(lo.get("qpc")) and integer(hi.get("qpc"))
            and integer(row["start_qpc"]) and integer(row["end_qpc"])
            and lo["qpc"]<=row["start_qpc"]<row["end_qpc"]<=hi["qpc"],"invalid client QPC bracket")
    return (row["end_qpc"]-row["start_qpc"])*10**9,f


def build_supplement(plan,psha,producer,ps,host,hs,raw,trace_name,trace_sha,bundle):
    case,cell=capture_inputs(plan,psha,producer,host)
    require(producer["schema"]=="gg-core-m34-m35-capture-v2","V2 unique request capture required")
    require(case["model"].startswith("G"),"native GGUF streaming trace only")
    require(sha256(raw).hexdigest()==trace_sha and trace_sha not in {ps,hs},"native trace pin mismatch")
    fn=template(psha,producer,ps,hs)
    # Validate roster, canonical nonce-derived wire IDs, bindings and host
    # identity using the existing normalization path, before any claims.
    refs={"producer_receipt":{"file":"producer","sha256":ps},
          "host_counters":{"file":"host","sha256":hs},
          "functional_evidence":{"file":"unused","sha256":"0"*64}}
    normalize(plan,psha,producer,host,fn,bundle,refs)
    records=parse_trace(raw,producer["daemon_pid"])
    fn["attachments"]=[dict(file=trace_name,sha256=trace_sha)]
    joined=0
    for pw,hw in zip(producer["waves"],host["waves"]):
        for row in pw["requests"]:
            e=records.get(row["wire_id"])
            # An unmatched, failed, or partial request remains unknown. A
            # worker may finish after the relay aborts, so only both successes
            # can establish a clean complete sample.
            if e is None or row["outcome"]!="ok" or not e["worker_ok"] or not e["consistent"]:
                continue
            if (e["stop_phase"] is not None or any(e[k] is None for k in OPTIONAL-{"stop_phase","native_ttft_ns"})
                    or row["accepted_tokens"] is None or row["completion_tokens"] is None
                    or row["finish_reason"] not in {"stop","length"}):
                continue
            require(e["prompt_tokens"]==e["terminal_prompt_tokens"]==row["accepted_tokens"]
                    and e["completion_tokens"]==e["sampled_non_eog"]==row["completion_tokens"],
                    "native/terminal token counts disagree")
            require(e["decode_commits"]==row["completion_tokens"]-(row["finish_reason"]=="length"),
                    "native/terminal finish reason disagreement")
            window,f=client_window(row,hw,cell)
            require(e["worker_elapsed_ns"]*f<=window,"worker timing exceeds client request window")
            # Zero nanos are not representable positive measurements in the
            # campaign screen; leave them null rather than invent 1ns.
            fn["requests"][row["id"]]=dict(anchor={k:row[k] for k in ANCHORS},
                evidence_sha256=trace_sha,quality="NOT_RUN",truncated=None,
                accepted_tokens=row["accepted_tokens"],completion_tokens=row["completion_tokens"],
                native_method="request-trace",native_ttft_ns=e["native_ttft_ns"] or None,
                prefill_ns=e["prefill_ns"] or None,decode_ns=e["decode_ns"] or None,
                prefill_tokens=e["prefill_tokens"],decode_commits=e["decode_commits"],
                greedy_prefix_sha256=None)
            joined+=1
    # Every unsupported/unjoined control and measurement stays template-null.
    return fn,joined


def main(argv=None):
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("plan","bundle"):
        p.add_argument("--"+key,type=Path,required=True)
    for key in ("plan-sha256","producer","producer-sha256","host","host-sha256","trace","trace-sha256","output"):
        p.add_argument("--"+key,required=True)
    a=p.parse_args(argv)
    try:
        require(a.bundle.is_dir() and not a.bundle.is_symlink(),"invalid bundle directory")
        require(len({a.producer,a.host,a.trace,a.output})==4 and
                len({a.producer_sha256,a.host_sha256,a.trace_sha256})==3,"distinct evidence files required")
        plan=strict(pinned(a.plan,a.plan_sha256))
        producer=strict(pinned(safe_path(a.bundle,a.producer),a.producer_sha256))
        host=strict(pinned(safe_path(a.bundle,a.host),a.host_sha256))
        raw=pinned(safe_path(a.bundle,a.trace),a.trace_sha256,MAX_RAW)
        fn,joined=build_supplement(plan,a.plan_sha256,producer,a.producer_sha256,host,a.host_sha256,
                                  raw,a.trace,a.trace_sha256,a.bundle)
        data=(json.dumps(fn,sort_keys=True,allow_nan=False)+"\n").encode()
        with safe_path(a.bundle,a.output).open("xb") as f:
            f.write(data)
        print(json.dumps(dict(status="NATIVE_TRACE_JOIN_ONLY",matched_requests=joined,
             file=a.output,sha256=sha256(data).hexdigest(),evidence_attested=False,release_authorized=False)))
        return 0
    except (ValueError,TypeError,KeyError,AttributeError,OSError,UnicodeError,RecursionError,OverflowError):
        # Do not print raw stderr, prompts or artifact contents.
        print("NATIVE TRACE REFUSED",file=sys.stderr)
        return 1


if __name__=="__main__":
    raise SystemExit(main())
