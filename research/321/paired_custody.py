"""Offline, synthetic-only #321 paired panel plan and capture normalization.

No subprocess, model, inference, network, directory scan, or automatic retries.
CLI plan emits a predeclared roster. CLI check binds the exact plan, panel,
profile and capture bundle, validates tagged sanitized terminal evidence and
produces descriptive statistics only. Hash pins do not attest native truth.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import sys

import panel as fixture
import paired_report as report

SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
MAX_BYTES = 32 * 1024**2
PROFILE = {
    "schema", "classification", "source_commit", "runtime_manifest_sha256",
    "model_manifest_sha256", "tokenizer_sha256", "host_manifest_sha256",
    "settings_sha256", "security_profile_sha256", "cache_policy_sha256",
    "context_limit", "output_limit", "admission_slots", "reps", "accepted_counts",
}
CAPTURE = {
    "tag", "message_sha256", "profile_sha256", "cache", "cache_evidence_sha256",
    "start_ns", "first_byte_ns", "end_ns", "exit_code", "terminal_lines",
    "stdout_text", "stdout_sha256", "truncated", "prefill_before_ns",
    "prefill_after_ns", "phase_serial_attested", "phase_evidence_sha256", "peak_working_set_bytes",
    "peak_sample_sha256", "failure_code",
}
FINISH = {"stop", "length"}
FAILURES = {"process-error", "refused", "cancelled", "deadline", "interrupted"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def integer(x, lo=0, hi=2**63-1):
    return type(x) is int and lo <= x <= hi


def digest(x, pattern=SHA):
    return isinstance(x, str) and bool(pattern.fullmatch(x))


def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf-8")


def hash_bytes(raw):
    return hashlib.sha256(raw).hexdigest()


def exact_json(raw):
    def unique(pairs):
        out = {}
        for k, v in pairs:
            require(k not in out, "duplicate JSON key")
            out[k] = v
        return out
    def reject(_):
        raise ValueError("noninteger or nonfinite JSON number")
    return json.loads(raw, object_pairs_hook=unique, parse_float=reject, parse_constant=reject)


def pinned(path, expected):
    require(digest(expected), "invalid SHA-256 pin")
    require(not path.is_symlink() and stat.S_ISREG(path.stat().st_mode), "not regular evidence file")
    with path.open("rb") as stream:
        raw = stream.read(MAX_BYTES + 1)
    require(len(raw) <= MAX_BYTES and hash_bytes(raw) == expected, "evidence size/digest mismatch")
    return raw


def validate_panel(panel):
    # Exact regeneration is the oracle and prevents a different question or
    # answer roster being smuggled in under a plausible synthetic label.
    require(isinstance(panel, dict) and isinstance(panel.get("cases"), list), "invalid panel")
    n, records = len(panel["cases"]), panel.get("records")
    require(integer(n, 1, 200) and integer(records, 4, 500), "panel size bound")
    require(canonical(panel) == canonical(fixture.build(n, records)), "synthetic panel identity mismatch")


def create_plan(panel, panel_sha, profile, profile_sha):
    validate_panel(panel)
    require(digest(panel_sha) and digest(profile_sha), "invalid panel/profile pin")
    require(isinstance(profile, dict) and set(profile) == PROFILE, "invalid profile fields")
    require(profile["schema"] == "gg-core-321-profile-v1" and profile["classification"] in {"SYNTHETIC", "DEV-RUN"},
            "invalid classification")
    require(digest(profile["source_commit"], COMMIT) and all(digest(v) for k, v in profile.items() if k.endswith("_sha256")),
            "invalid identity digest")
    ctx, limit, reps = profile["context_limit"], profile["output_limit"], profile["reps"]
    require(integer(ctx, 1, 2**31) and integer(limit, 1, ctx) and integer(reps, 1, 100)
            and integer(profile["admission_slots"], 1, 1), "invalid execution limits")
    counts = profile["accepted_counts"]
    expected = {case["case_sha256"] for case in panel["cases"]}
    require(isinstance(counts, dict) and set(counts) == expected, "missing or extra tokenizer case")
    schedule = []
    blocked = []
    for idx, case in enumerate(panel["cases"]):
        cid = case["case_sha256"]
        count = counts[cid]
        require(isinstance(count, dict) and set(count) == set(report.ARMS) and
                all(integer(v, 1) for v in count.values()), "invalid exact tokenizer counts")
        for arm in report.ARMS:
            if count[arm] + limit > ctx:
                blocked.append({"case_sha256": cid, "arm": arm, "reason": "context-overflow"})
        # Cold then warm within each arm. Alternate arm order by case/rep.
        # This is a proposed execution order, not proof of cache state.
        for rep in range(reps):
            arms = report.ARMS if (idx + rep) % 2 == 0 else report.ARMS[::-1]
            for arm in arms:
                message_hash = hash_bytes(canonical(case["arms"][arm]))
                for cache in report.CACHES:
                    identity = [panel_sha, profile_sha, cid, arm, cache, rep, message_hash]
                    tag = hash_bytes(canonical(identity))[:32]
                    schedule.append({"tag": tag, "case_sha256": cid, "arm": arm, "cache": cache, "rep": rep,
                                     "message_sha256": message_hash, "expected_prompt_tokens": count[arm]})
    require(len({s["tag"] for s in schedule}) == len(schedule), "request tag collision")
    return {"schema": "gg-core-321-plan-v1", "panel_sha256": panel_sha, "profile_sha256": profile_sha,
            "profile": profile, "schedule": schedule, "blocked": blocked,
            "classification": profile["classification"]}


def parse_terminal(lines, tag, limit):
    require(isinstance(lines, list) and len(lines)==1, "expected one terminal receipt")
    line=lines[0]
    require(isinstance(line, str) and len(line) <= 4096 and "\n" not in line and "\r" not in line,
            "invalid sanitized terminal line")
    prefix = "gg-core-stream:" + tag + ":"
    require(line.startswith(prefix), "terminal request tag mismatch")
    term = exact_json(line[len(prefix):])
    require(isinstance(term, dict) and {"prompt_tokens", "completion_tokens", "finish_reason"} <= set(term),
            "terminal counts missing")
    require(integer(term["prompt_tokens"], 1) and integer(term["completion_tokens"], 1, limit)
            and term["finish_reason"] in FINISH, "terminal count or finish invalid")
    # No additional terminal metadata is printed from this input.
    return term


def normalize(capture, cell, plan):
    require(isinstance(capture, dict) and set(capture) == CAPTURE, "capture fields")
    require(capture["tag"] == cell["tag"] and capture["message_sha256"] == cell["message_sha256"]
            and capture["profile_sha256"] == plan["profile_sha256"] and capture["cache"] == cell["cache"],
            "request/profile/cache mismatch")
    require(digest(capture["cache_evidence_sha256"]), "cache evidence digest missing")
    start, first, end = (capture[k] for k in ("start_ns", "first_byte_ns", "end_ns"))
    require(integer(start) and integer(end) and start < end and
            (first is None or integer(first, start, end)), "invalid client clock")
    text = capture["stdout_text"]
    require(isinstance(text, str) and len(text) <= 65536 and
            hash_bytes(text.encode("utf-8")) == capture["stdout_sha256"], "retained stdout mismatch")
    require(type(capture["exit_code"]) is int and type(capture["truncated"]) is bool, "invalid outcome")
    out = {k: cell[k] for k in ("case_sha256","arm","cache","rep")}
    out.update(prompt_tokens=None, completion_tokens=None, ttft_s=None if first is None else (first-start)/1e9,
               total_s=(end-start)/1e9, prefill_ms=None, peak_working_set_mib=None,
               output_text=text, finish_reason="error")
    flags = []
    if capture["exit_code"] == 0:
        require(capture["failure_code"] is None and first is not None and bool(text), "missing successful stdout")
        term = parse_terminal(capture["terminal_lines"], cell["tag"], plan["profile"]["output_limit"])
        out.update(prompt_tokens=term["prompt_tokens"], completion_tokens=term["completion_tokens"],
                   finish_reason=term["finish_reason"])
        if term["prompt_tokens"] != cell["expected_prompt_tokens"] or capture["truncated"]:
            # Even a plausible answer cannot establish a matched comparison if
            # the actual accepted context differs from the predeclared input.
            out["finish_reason"] = "error"
            flags.append("accepted-context-mismatch-or-truncation")
    else:
        require(capture["failure_code"] in FAILURES, "invalid failure code")
        if capture["failure_code"] in {"refused", "cancelled", "deadline"}:
            out["finish_reason"] = capture["failure_code"]
        flags.append(capture["failure_code"])
        # Failure output remains for audit but is never scored as right.
        require(isinstance(capture["terminal_lines"], list) and len(capture["terminal_lines"])<=1, "invalid failure terminal")
    before, after = capture["prefill_before_ns"], capture["prefill_after_ns"]
    require(type(capture["phase_serial_attested"]) is bool, "phase attribution missing")
    require(all(v is None or integer(v) for v in (before, after)), "invalid phase counters")
    if before is not None and after is not None and capture["phase_serial_attested"]:
        require(digest(capture["phase_evidence_sha256"]), "phase evidence digest missing")
        require(after >= before, "regressed native phase counter")
        require(after-before <= end-start, "native phase exceeds client duration")
        out["prefill_ms"] = (after-before)/1e6
    else:
        flags.append("native-prefill-unmeasured")
    peak = capture["peak_working_set_bytes"]
    if peak is not None:
        require(integer(peak, 1) and digest(capture["peak_sample_sha256"]), "peak sampling evidence missing")
        out["peak_working_set_mib"] = peak/2**20
    else:
        require(capture["peak_sample_sha256"] is None, "unexpected peak digest")
        flags.append("peak-working-set-unmeasured")
    return out, flags


def check(panel, panel_sha, profile, profile_sha, plan, plan_sha, bundle):
    require(canonical(plan) == canonical(create_plan(panel, panel_sha, profile, profile_sha)),
            "plan differs from independently pinned inputs")
    require(isinstance(bundle, dict) and set(bundle) == {"schema","plan_sha256","captures"}
            and bundle["schema"] == "gg-core-321-captures-v1" and bundle["plan_sha256"] == plan_sha
            and isinstance(bundle["captures"], list), "invalid capture index")
    roster = {cell["tag"]: (index,cell) for index,cell in enumerate(plan["schedule"])}
    seen, rows, outcomes, cache_digests = set(), [], {}, set()
    last_index, last_end = -1, -1
    blocked = {(b["case_sha256"], b["arm"]) for b in plan["blocked"]}
    for cap in bundle["captures"]:
        require(isinstance(cap, dict) and isinstance(cap.get("tag"), str) and cap["tag"] in roster
                and cap["tag"] not in seen, "unknown or duplicate capture")
        tag = cap["tag"]
        index,cell = roster[tag]
        require(index > last_index and integer(cap.get("start_ns")) and cap["start_ns"] >= last_end,
                "capture ordering or serial attribution mismatch")
        require((cell["case_sha256"], cell["arm"]) not in blocked, "capture for blocked context")
        seen.add(tag)
        row, flags = normalize(cap, cell, plan)
        require(cap["cache_evidence_sha256"] not in cache_digests, "cache evidence reused")
        cache_digests.add(cap["cache_evidence_sha256"])
        last_index,last_end = index,cap["end_ns"]
        rows.append(row)
        outcomes[tag] = flags
    statistics = report.report(panel, rows, profile["reps"])
    return {"schema": "gg-core-321-custody-report-v1", "status": "HOLD",
            "classification": profile["classification"], "plan_sha256": plan_sha,
            "blocked": plan["blocked"], "missing_tags": sorted(set(roster)-seen),
            "capture_flags": outcomes, "paired": statistics,
            "native_ttft": "NOT_OBSERVED", "kv_residency": "NOT_OBSERVED",
            "cache_conditions": "PLANNED_LABELS_ONLY_NOT_OBSERVED",
            "external_comparator": "NOT_RUN", "evidence_attested": False,
            "release_authorized": False, "metadata_complete": not plan["blocked"] and len(seen)==len(roster)}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("plan","check"))
    for name in ("panel","profile","plan","captures"):
        parser.add_argument("--"+name, type=Path, required=name in ("panel","profile"))
        parser.add_argument("--"+name+"-sha256", required=name in ("panel","profile"))
    args = parser.parse_args(argv)
    try:
        panel = exact_json(pinned(args.panel,args.panel_sha256))
        profile = exact_json(pinned(args.profile,args.profile_sha256))
        if args.command == "plan":
            result = create_plan(panel,args.panel_sha256,profile,args.profile_sha256)
            rc = 2 if result["blocked"] else 0
        else:
            require(all(x is not None for x in (args.plan,args.plan_sha256,args.captures,args.captures_sha256)),
                    "plan and capture pins required")
            plan = exact_json(pinned(args.plan,args.plan_sha256))
            bundle = exact_json(pinned(args.captures,args.captures_sha256))
            result = check(panel,args.panel_sha256,profile,args.profile_sha256,plan,args.plan_sha256,bundle)
            rc = 0 if (result["metadata_complete"] and not any(result["capture_flags"].values()) and
                       all(x["finish_counts"]["stop"] == x["requests"] for x in result["paired"]["cells"].values())) else 2
        print(json.dumps(result,sort_keys=True,allow_nan=False))
        return rc
    except (ValueError, OSError, TypeError, KeyError, RecursionError, OverflowError):
        print("Invalid or unpinned synthetic campaign input",file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
