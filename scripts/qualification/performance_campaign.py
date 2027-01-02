"""Offline M3.4/M3.5 evidence screen. Never runs inference or grants acceptance."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import sys

from performance_campaign_metrics import fields, integer, label, optional_integer, pair, require, sample_gaps, summarize, window

SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
MODELS = {"G1", "G2", "G3", "G4", "E", "C"}
CUDA = {"G1", "G4"}
MAX_JSON = 16 * 1024**2
MAX_RAW = 128 * 1024**2
MAX_TOTAL_RAW = 512 * 1024**2
MAX_SAMPLES = 30000
CLASSES = {"SYNTHETIC", "DEV-RUN", "DEVELOPMENT-QUALIFIED", "RELEASE-CANDIDATE"}
CONTROLS = {"auth_refusal", "cancel", "deadline", "unload_reload", "recovery"}


def digest(value, pattern=SHA):
    return isinstance(value, str) and bool(pattern.fullmatch(value))


def strict(raw):
    def unique(pairs):
        result = {}
        for k, v in pairs:
            require(k not in result, "duplicate JSON key")
            result[k] = v
        return result
    def rejected(_):
        raise ValueError("nonfinite JSON")
    # The schema uses integers only, preserving exact ticks rather than rounded floats.
    return json.loads(raw, object_pairs_hook=unique, parse_constant=rejected, parse_float=rejected)


def pinned(path, sha, limit=MAX_JSON, retain=True):
    require(digest(sha), "invalid pin")
    # Read-only admission. No symlink final component or special-device reads.
    require(not path.is_symlink() and stat.S_ISREG(path.stat().st_mode), "not a regular evidence file")
    total, h, chunks = 0, hashlib.sha256(), []
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(65536), b""):
            total += len(chunk)
            require(total <= limit, "evidence exceeds size bound")
            h.update(chunk)
            if retain:
                chunks.append(chunk)
    require(h.hexdigest() == sha, "evidence SHA-256 mismatch")
    return b"".join(chunks) if retain else total


def plan_check(plan):
    fields(plan, "schema classification source_commit version host security_profile_sha256 builds cases cells max_bracket_slack_ms", "plan fields")
    require(plan["schema"] == "gg-core-m34-m35-plan-v1" and plan["classification"] in CLASSES,
            "plan schema/classification")
    require(digest(plan["source_commit"], COMMIT) and label(plan["version"]) and
            digest(plan["security_profile_sha256"]), "source/security identity")
    host = plan["host"]
    fields(host, "manifest_sha256 gpu_device_sha256 logical_cpus", "host fields")
    require(digest(host["manifest_sha256"]) and digest(host["gpu_device_sha256"])
            and integer(host["logical_cpus"], 1, 1024), "host identity")
    require(integer(plan["max_bracket_slack_ms"], 1, 1000), "predeclared bracket slack")
    builds = plan["builds"]
    fields(builds, "cpu cuda", "build arms")
    for build in builds.values():
        fields(build, "archive_sha256 exe_sha256 runtime_manifest_sha256 build_recipe_sha256", "build fields")
        require(all(digest(x) for x in build.values()), "build digest")
    cases, cells = {}, {}
    require(isinstance(plan["cases"], list) and 0 < len(plan["cases"]) <= 64, "case count")
    for c in plan["cases"]:
        fields(c, "id model model_manifest_sha256 tokenizer_sha256 license_sha256 input_sha256 rubric_sha256 "
               "settings_sha256 context expected_input_tokens max_output_tokens greedy", "case fields")
        require(label(c["id"]) and c["id"] not in cases and c["model"] in MODELS, "case/model identity")
        require(all(digest(c[k]) for k in c if k.endswith("_sha256")), "case digest")
        require(integer(c["context"], 1, 2**31) and integer(c["expected_input_tokens"],1,c["context"]) and integer(c["max_output_tokens"], 0, 65536)
                and type(c["greedy"]) is bool, "case settings")
        require((c["max_output_tokens"] > 0) == c["model"].startswith("G") and
                (not c["greedy"] or c["model"].startswith("G")), "task-specific settings")
        require(c["expected_input_tokens"]+c["max_output_tokens"]<=c["context"],"planned input and output exceed context")
        cases[c["id"]] = c
    require(isinstance(plan["cells"], list) and 0 < len(plan["cells"]) <= 512, "cell count")
    keys, invocation_ids, warmups, total = set(), set(), set(), 0
    for cell in plan["cells"]:
        fields(cell, "id case arm threads mode concurrency waves invocation_id warmup_id", "cell fields")
        require(all(label(cell[k]) for k in ("id", "case", "invocation_id", "warmup_id")), "cell identity")
        require(cell["id"] not in cells and cell["case"] in cases and
                cell["invocation_id"] not in invocation_ids and cell["warmup_id"] not in warmups, "duplicate cell or invocation")
        require(cell["arm"] in builds and cell["threads"] in {"8", "auto"} and
                cell["mode"] in {"warm", "after-model-reload"}, "cell settings")
        require(cell["arm"] != "cuda" or cases[cell["case"]]["model"] in CUDA, "outside approved CUDA matrix")
        require(integer(cell["concurrency"], 1, 8) and cell["concurrency"] in {1,4,8}
                and integer(cell["waves"], 10 if cell["concurrency"] == 1 else 1, 250), "cell sample plan")
        key = pair_key(cell) + (cell["arm"],)
        require(key not in keys, "duplicate planned comparison cell")
        keys.add(key)
        invocation_ids.add(cell["invocation_id"])
        warmups.add(cell["warmup_id"])
        total += cell["concurrency"] * cell["waves"]
        require(total <= MAX_SAMPLES, "campaign sample bound")
        cells[cell["id"]] = cell
    return cases, cells


def pair_key(cell):
    return tuple(cell[k] for k in ("case", "threads", "mode", "concurrency", "waves"))


def coverage(cases, cells):
    # Explicit completeness accounting, not a new owner-approved acceptance threshold.
    present = {(cases[c["case"]]["model"], c["arm"], c["threads"], c["concurrency"]) for c in cells.values()}
    wanted = {(m, "cpu", t, 1) for m in MODELS for t in ("8", "auto")}
    wanted |= {(m, "cuda", t, 1) for m in CUDA for t in ("8", "auto")}
    # G4 CPU is an explicitly diagnostic comparator, not a CPU support promise.
    gaps = ["/".join(map(str, k)) for k in sorted(wanted-present)]
    for arm in ("cpu", "cuda"):
        for c in (1,4,8):
            if not any(m == "G1" and a == arm and n == c for m,a,t,n in present):
                gaps.append(f"G1/{arm}/contention-{c}")
    return gaps


def binding(plan, case, cell):
    return {"source_commit": plan["source_commit"], "version": plan["version"],
            "classification": plan["classification"], "host": plan["host"],
            "security_profile_sha256": plan["security_profile_sha256"],
            "build": plan["builds"][cell["arm"]], "case": case, "cell": cell}


def same(a, b):
    # Avoid Python bool/int equivalence across pinned nested fields.
    return json.dumps(a, sort_keys=True, separators=(",", ":")) == json.dumps(b, sort_keys=True, separators=(",", ":"))


def safe_path(bundle, name):
    require(isinstance(name, str) and bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,100}", name)),
            "invalid flat bundle filename")
    return bundle / name


def artifacts(bundle, refs, cache, attachments, attachment_reads):
    fields(refs, "producer_receipt host_counters functional_evidence", "raw receipt references")
    names = []
    for ref in refs.values():
        fields(ref, "file sha256", "raw reference fields")
        path = safe_path(bundle, ref["file"])
        names.append(path.name)
        require(path.name not in cache and ref["sha256"] not in {h for h,_ in cache.values()},
                "raw invocation evidence reused")
        require(path.name not in attachments and ref["sha256"] not in {h for h,_ in attachments.values()},
                "raw invocation evidence reused as attachment")
        size = pinned(path, ref["sha256"], MAX_RAW, retain=False)
        cache[path.name] = (ref["sha256"], size)
        require(sum(n for _, n in cache.values()) + attachment_reads[0] <= MAX_TOTAL_RAW,
                "raw evidence bundle bound")
    require(len(set(names)) == 3, "distinct raw evidence files required")


def replay_capture(doc, plan, plan_sha, bundle, raw_cache, attachments, attachment_reads):
    """Rebuild capture-derived data from original pinned bytes, not edited summaries.

    Legacy raw receipts are deliberately opaque and cannot acquire capture provenance
    merely by adding a field. A schema-recognized capture cannot discard provenance.
    Shared attachments may recur only under the same file name, hash and size.
    """
    refs=doc["raw"]
    parsed={}
    for role in ("producer_receipt","host_counters","functional_evidence"):
        ref=refs[role]
        size=raw_cache[ref["file"]][1]
        if "capture_provenance" not in doc and role=="functional_evidence":
            continue
        if size>MAX_JSON and "capture_provenance" not in doc:
            continue
        data=pinned(safe_path(bundle,ref["file"]),ref["sha256"])
        if "capture_provenance" in doc:
            parsed[role]=strict(data)
        else:
            try:
                parsed[role]=strict(data)
            except (ValueError,UnicodeError,RecursionError):
                # Original non-capture evidence may be non-JSON. No semantic
                # interpretation is attempted for these older opaque receipts.
                pass
    schemas={"gg-core-m34-m35-capture-v1","gg-core-m34-m35-capture-v2",
             "gg-core-m34-m35-host-capture-v1"}
    recognized=any(isinstance(v,dict) and isinstance(v.get("schema"),str)
                   and v["schema"] in schemas for v in parsed.values())
    if "capture_provenance" not in doc:
        require(not recognized,"capture provenance removed")
        return

    def read_attachment(path, sha, limit):
        name=path.name
        require(name not in raw_cache and sha not in {h for h,_ in raw_cache.values()},
                "attachment reused as invocation evidence")
        if name in attachments:
            require(attachments[name][0]==sha,"shared attachment changed")
        else:
            require(sha not in {h for h,_ in attachments.values()},"attachment content duplicated under another name")
        # Repeated references are re-read and charged on every occurrence.
        remaining=MAX_TOTAL_RAW-sum(n for _,n in raw_cache.values())-attachment_reads[0]
        require(remaining>=0 and path.stat().st_size<=remaining,"raw evidence bundle bound including attachments")
        size=pinned(path,sha,min(limit,remaining),retain=False)
        attachment_reads[0]+=size
        if name in attachments:
            require(attachments[name]==(sha,size),"shared attachment changed")
        else:
            attachments[name]=(sha,size)
        return size

    # Local import avoids the existing normalizer->campaign dependency cycle
    # during initial module load.
    from performance_campaign_normalize import normalize
    rebuilt=normalize(plan,plan_sha,parsed["producer_receipt"],parsed["host_counters"],
                      parsed["functional_evidence"],bundle,refs,read_attachment)
    require(same(doc,rebuilt),"normalized receipt does not replay from pinned inputs")


def recorded(doc, plan, plan_sha, case, cell, bundle, raw_cache, attachments, attachment_reads, ids):
    require(isinstance(doc,dict),"record fields")
    base_fields="schema binding warmup host_attestation security controls device memory resolved_threads raw waves"
    if "capture_provenance" in doc:
        fields(doc,base_fields+" capture_provenance","record fields")
    else:
        fields(doc,base_fields,"record fields")
    require(doc["schema"] == "gg-core-m34-m35-record-v1" and same(doc["binding"], binding(plan,case,cell)),
            "plan/receipt binding mismatch")
    artifacts(bundle,doc["raw"],raw_cache,attachments,attachment_reads)
    replay_capture(doc,plan,plan_sha,bundle,raw_cache,attachments,attachment_reads)
    reasons = set()
    if doc["resolved_threads"] is None:
        reasons.add("resolved-thread-count-unmeasured")
    else:
        require(integer(doc["resolved_threads"],1,plan["host"]["logical_cpus"]) and
                (cell["threads"]!="8" or doc["resolved_threads"]==8),"resolved threads mismatch")
    if "capture_provenance" in doc:
        c=doc["capture_provenance"]
        fields(c,"abort post_custody loaded_model_identity warmup_evidence","capture provenance")
        require((c["abort"] is None or label(c["abort"])) and type(c["post_custody"]) is bool
                and c["loaded_model_identity"] in {"PASS","FAIL","NOT_RUN"}
                and c["warmup_evidence"] in {"PASS","FAIL","NOT_RUN"},"capture provenance invalid")
        if c["abort"] is not None or c["post_custody"] is not True:
            reasons.add("capture-incomplete-or-custody-failed")
        if c["loaded_model_identity"]!="PASS" or c["warmup_evidence"]!="PASS":
            reasons.add("loaded-model-or-warmup-evidence-unconfirmed")
    warm = doc["warmup"]
    fields(warm,"id outcome quiescent start_qpc end_qpc qpc_frequency","warmup fields")
    require(warm["id"] == cell["warmup_id"] and integer(warm["start_qpc"]) and integer(warm["end_qpc"]) and integer(warm["qpc_frequency"],1) and warm["start_qpc"] < warm["end_qpc"], "undeclared warmup")
    if warm["outcome"] != "cancelled" or warm["quiescent"] is not True:
        reasons.add("warmup-cancel-or-quiescence-unconfirmed")
    fields(doc["host_attestation"],"idle_physical_host no_build_download_vm_game","host attestation fields")
    fields(doc["security"],"auth sandbox ingress egress offline","security fields")
    if not all(v is True for v in doc["host_attestation"].values()):
        reasons.add("idle-physical-host-not-attested")
    if not all(v is True for v in doc["security"].values()):
        reasons.add("security-parity-not-recorded")
    require(isinstance(doc["controls"],dict) and set(doc["controls"])==CONTROLS and
            all(v in {"PASS","FAIL","NOT_RUN"} for v in doc["controls"].values()),"control fields")
    if any(v!="PASS" for v in doc["controls"].values()):
        reasons.add("functional-recovery-not-pass")
    dev = doc["device"]
    fields(dev,"observed_arm offloaded_layers device_sha256","device fields")
    require(optional_integer(dev["offloaded_layers"]) and dev["observed_arm"] in {"cpu","cuda","unknown"}, "device receipt")
    if dev["offloaded_layers"] is None or dev["observed_arm"] != cell["arm"] or (cell["arm"]=="cuda" and
            (dev["offloaded_layers"]==0 or dev["device_sha256"]!=plan["host"]["gpu_device_sha256"])) or (
            cell["arm"]=="cpu" and (dev["offloaded_layers"]!=0 or dev["device_sha256"] is not None)):
        reasons.add("native-device-or-offload-unconfirmed")
    mem = doc["memory"]
    fields(mem,"peak_rss_bytes peak_private_bytes per_process_vram_peak_bytes rss_reclaimed_bytes vram_reclaimed_bytes load_ns unload_ns","memory fields")
    require(all(optional_integer(v) for v in mem.values()),"invalid memory measurement")
    if any(mem[k] is None for k in ("peak_rss_bytes","peak_private_bytes","rss_reclaimed_bytes","load_ns","unload_ns")):
        reasons.add("memory-or-lifecycle-unmeasured")
    if cell["arm"]=="cuda" and (not integer(mem["per_process_vram_peak_bytes"],1)
                              or mem["vram_reclaimed_bytes"] is None):
        reasons.add("process-vram-or-reclaim-unmeasured")
    require(isinstance(doc["waves"],list) and len(doc["waves"])==cell["waves"], "incomplete cell waves")
    samples, total, external, previous_end, freq, pid, last_system, last_daemon_ticks = [], 0, 0, warm["end_qpc"], None, None, None, None
    wave_throughput = []
    for number,wave in enumerate(doc["waves"],1):
        require(isinstance(wave,dict) and wave.get("wave")==number and type(wave.get("wave")) is int,"wave order")
        rows,(lo,hi,f,t,e,daemon_pid,daemon_begin,daemon_end)=window(wave,cell,plan["host"],plan["max_bracket_slack_ms"],ids)
        require(lo>=previous_end and f==warm["qpc_frequency"] and (freq is None or freq==f),"overlapping windows or QPC frequency drift")
        require(pid is None or daemon_pid==pid, "daemon PID changed during invocation")
        require(last_daemon_ticks is None or daemon_begin>=last_daemon_ticks, "daemon CPU counter regressed between waves")
        last_daemon_ticks=daemon_end
        require(last_system is None or all(wave["before"]["system"][k]>=v for k,v in last_system.items()),
                "system counters regressed between waves")
        previous_end,freq,pid,last_system=hi,f,daemon_pid,wave["after"]["system"]
        elapsed=(max(r["end_qpc"] for r in rows)-min(r["start_qpc"] for r in rows))/f
        wave_throughput.append(sum(r["outcome"]=="ok" for r in rows)/elapsed)
        total,external=total+t,external+e
        for row in sorted(rows,key=lambda x:x["slot"]):
            reasons.update(sample_gaps(row,case))
            samples.append(row)
    if 10*external>=total:
        reasons.add("external-cpu-not-strictly-below-10-percent")
    observed = [r for r in samples if r["outcome"]=="ok"]
    return {"status":"HOLD" if reasons else "OBSERVED_REVIEW", "reasons":sorted(reasons),
            "sample_count":len(samples),"success_count":len(observed),
            "outcome_counts":{k:sum(r["outcome"]==k for r in samples) for k in ("ok","refused","cancelled","deadline","failed")},
            "quality_counts":{k:sum(r["quality"]==k for r in samples) for k in ("PASS","FAIL","NOT_RUN")},
            "external_cpu":{"external_ticks":external,"capacity_ticks":total,"pct":100*external/total},
            "client_total_ms":summarize([r["client_total_ms"] for r in observed]),
            "client_first_text_ms":summarize([r["client_first_text_ms"] for r in observed if r["client_first_text_ms"] is not None]),
            "native_ttft_ns":summarize([r["native_ttft_ns"] for r in observed if r["native_ttft_ns"] is not None]),
            "native_prefill_ns":summarize([r["prefill_ns"] for r in observed if r["prefill_ns"] is not None]),
            "native_decode_ns":summarize([r["decode_ns"] for r in observed if r["decode_ns"] is not None]),
            "native_prefill_tokens_per_s":summarize([r["prefill_tokens"]*1e9/r["prefill_ns"] for r in observed if r["prefill_tokens"] is not None and r["prefill_ns"] is not None]),
            "native_decode_commits_per_s":summarize([r["decode_commits"]*1e9/r["decode_ns"] for r in observed if r["decode_commits"] is not None and r["decode_ns"] is not None]),
            "completed_requests_per_s_by_wave":summarize(wave_throughput),
            "memory":mem,"resolved_threads":doc["resolved_threads"],"samples":samples}


def screen(plan,index,bundle,plan_sha):
    cases,cells=plan_check(plan)
    fields(index,"schema plan_sha256 records","index fields")
    require(index["schema"]=="gg-core-m34-m35-index-v1" and index["plan_sha256"]==plan_sha,"index plan pin mismatch")
    require(isinstance(index["records"],dict) and set(index["records"])<=set(cells),"unknown receipt cell")
    results,ids,cache,files={},{c["warmup_id"] for c in cells.values()}, {},set()
    attachments={}
    attachment_reads=[0]
    total_receipt_bytes=0
    for cell_id,cell in cells.items():
        if cell_id not in index["records"]:
            results[cell_id]={"status":"NOT_RUN","reasons":["missing-pinned-receipt"]}
            continue
        pin=index["records"][cell_id]
        if isinstance(pin,dict) and pin.get("status")=="NOT_RUN":
            fields(pin,"status reason","not-run disposition")
            require(label(pin["reason"]),"invalid not-run reason code")
            results[cell_id]={"status":"NOT_RUN","reasons":[pin["reason"]]}
            continue
        fields(pin,"file sha256","record pin")
        path=safe_path(bundle,pin["file"])
        require(path.name not in files,"duplicate receipt file")
        files.add(path.name)
        try:
            raw=pinned(path,pin["sha256"],min(MAX_JSON,128*1024**2-total_receipt_bytes))
            total_receipt_bytes+=len(raw)
            doc=strict(raw)
            results[cell_id]=recorded(doc,plan,plan_sha,cases[cell["case"]],cell,bundle,cache,attachments,attachment_reads,ids)
        except (ValueError,OSError,TypeError,KeyError,UnicodeError,RecursionError,OverflowError) as exc:
            # Keep invalid cell; avoid replaying potentially sensitive receipt fields.
            results[cell_id]={"status":"INVALID","reasons":[str(exc) if type(exc) is ValueError and
                                                             not isinstance(exc,(json.JSONDecodeError,UnicodeError))
                                                             else type(exc).__name__]}
    by_pair={}
    for cid,c in cells.items():
        by_pair.setdefault(pair_key(c),{})[c["arm"]]=cid
    pairs=[]
    for key,arms in sorted(by_pair.items()):
        if cases[key[0]]["model"] not in CUDA:
            continue
        out={"key":list(key),"arms":arms}
        if set(arms)!={"cpu","cuda"} or any(results[c]["status"]!="OBSERVED_REVIEW" for c in arms.values()):
            out.update(status="HOLD",reason="missing-or-ineligible-matched-arm")
        else:
            out.update(pair(results[arms["cpu"]],results[arms["cuda"]],cases[key[0]]))
        pairs.append(out)
    gaps=coverage(cases,cells)
    return {"status":"HOLD", "classification":plan["classification"],"coverage_gaps":gaps,
            "cells":{c:{k:v for k,v in r.items() if k!="samples"} for c,r in results.items()},
            "pairs":pairs,"source_commit":plan["source_commit"],"plan_sha256":plan_sha,
            "metadata_screen_complete":not gaps and all(r["status"]=="OBSERVED_REVIEW" for r in results.values())
                                       and bool(pairs) and all(p["status"]=="DESCRIPTIVE_MATCH_ONLY" for p in pairs),
            "owner_parity_tolerance":"NOT_SET","evidence_attested":False,"release_authorized":False,
            "note":"Raw file custody and recorded assertions only; no signer, native truth, scope approval or ranking established."}


def main(argv=None):
    p=argparse.ArgumentParser(description=__doc__)
    for opt in ("plan","index","bundle"):
        p.add_argument("--"+opt,type=Path,required=True)
    for opt in ("plan-sha256","index-sha256"):
        p.add_argument("--"+opt,required=True)
    a=p.parse_args(argv)
    try:
        require(a.bundle.is_dir() and not a.bundle.is_symlink(),"invalid evidence bundle")
        report=screen(strict(pinned(a.plan,a.plan_sha256)),strict(pinned(a.index,a.index_sha256)),a.bundle,a.plan_sha256)
        print(json.dumps(report,sort_keys=True,allow_nan=False))
        return 0 if report["metadata_screen_complete"] else 2
    except (ValueError,OSError,TypeError,KeyError,UnicodeError,RecursionError,OverflowError):
        print("INVALID: campaign plan/index rejected",file=sys.stderr)
        return 1


if __name__=="__main__":
    raise SystemExit(main())
