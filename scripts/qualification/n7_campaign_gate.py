"""Opt-in #184 OD-14/OD-17 campaign gate; never a release authorization.

Each --run is a completed, pinned -V1Campaign invocation. Read traces WITHIN
their originating invocation: native queue IDs reset across daemon launches.
The full matrix and original R1-R8/D2 limits remain mandatory.
"""
import argparse
import collections
import json
from pathlib import Path
import re
import sys
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
import host_load_sampler as host
import n7_assemble as asm
import n7_d2_screen as d2
import n7_stop_stage_report as gate
import stop_cpu_equivalence as eq

CONTEXTS = (8192, 16384)
THREADS = (0, 1, 2)
MEASURED = tuple(asm.MEASURED)
CANCELS = ("prefillCancel", "decodeCancel", "streamCancel", "queuedCancel")
PLAN_FIELDS = {"schema", "warmupKind", "warmupCount", "warmupAfterMs", "idlePhysicalHostAttested",
               "externalCpuDefinition", "contexts", "threads", "collectStopCpuObserver"}


def require(ok, reason):
    if not ok:
        raise gate.BadInput(reason)


def passive(env):
    if not isinstance(env, list) or not all(isinstance(e, dict) for e in env):
        return False
    matches = [e for e in env if isinstance(e.get("name"), str)
               and e["name"].upper() == "OMP_WAIT_POLICY"]
    return matches == [{"name": "OMP_WAIT_POLICY", "state": "set", "value": "PASSIVE"}]


def subset(value, allowed):
    return (isinstance(value, list) and bool(value) and all(type(x) is int and x in allowed for x in value)
            and len(set(value)) == len(value))


def load_ticks(row):
    """Return raw measured other-process/capacity ticks, never clamp or round."""
    sample = row.get("hostLoadSample")
    require(isinstance(sample, dict) and sample.get("sampler") == "system-times-v1"
            and sample.get("valid") is True, "missing valid host sample")
    begin, end = sample.get("begin"), sample.get("end")
    require(isinstance(begin, dict) and isinstance(end, dict), "missing host snapshots")
    for name in ("qpc", "qpcFrequency", "logicalCpus"):
        require(all(host.natural(s.get(name)) for s in (begin, end)), "invalid host clock")
    require(0 < begin["qpcFrequency"] == end["qpcFrequency"]
            and 0 < begin["logicalCpus"] == end["logicalCpus"]
            and begin["qpc"] < end["qpc"], "inconsistent host clock")
    # Conservative reading of OD-14: only the measured daemon is excluded.
    # Harness, observer, sampler, other daemons and all other work count.
    role = "daemon:" + row["tag"]
    result = host.external_load(begin, end, [role], [role])
    require(not result["reasons"] and result["pct"] is not None, "invalid host counters")
    total = result["totalTicks"]
    other = result["busyTicks"] - result["excludedTicks"]
    require(0 <= other <= total, "negative or inconsistent host accounting residue")
    return other, total, begin["qpc"], end["qpc"], begin["qpcFrequency"], begin["logicalCpus"]


def plan_for(rows, args):
    require(bool(rows) and rows[0].get("kind") == "invocation", "invocation plan must precede evidence")
    inv = rows[0]
    require(sum(r.get("kind") == "invocation" for r in rows) == 1, "expected exactly one invocation")
    ident = inv.get("invocationId")
    require(isinstance(ident, str) and re.fullmatch("[0-9a-f]{32}", ident), "invalid invocation ID")
    plan = inv.get("campaignPlan")
    require(isinstance(plan, dict) and set(plan) == PLAN_FIELDS, "missing explicit campaign plan")
    require(plan["schema"] == "n7-v1-campaign-v1" and plan["warmupKind"] == "prefillCancel"
            and type(plan["warmupCount"]) is int and plan["warmupCount"] == 1
            and type(plan["warmupAfterMs"]) is int and plan["warmupAfterMs"] == 1500
            and plan["idlePhysicalHostAttested"] is True
            and plan["externalCpuDefinition"] == "all-except-measured-daemon"
            and plan["collectStopCpuObserver"] is True and inv.get("collectHostLoad") is True,
            "warm-up, host or observer policy missing")
    require(passive(inv.get("ompEnvironment")), "invocation PASSIVE not recorded")
    require(subset(plan["contexts"], CONTEXTS) and subset(plan["threads"], THREADS), "invalid declared configuration")
    offset, reps = inv.get("repOffset"), inv.get("reps")
    require(type(offset) is int and type(reps) is int and 0 <= offset < args.reps
            and 0 < reps <= args.reps - offset, "invalid invocation repetition range")
    identities = [r for r in rows if r.get("kind") == "identity"]
    require(len(identities) == 1 and identities[0].get("label") in args.labels, "exactly one pinned label per invocation")
    label = identities[0]["label"]
    tags = {f"{label}-ctx{c}-t{t}" for c in plan["contexts"] for t in plan["threads"]}
    first = f"{label}-ctx{plan['contexts'][0]}-t{plan['threads'][0]}"
    return ident, tags, first, offset, reps


def inspect_run(rows, args):
    """Validate all invocation rows. Return measurements and invalid-host reasons."""
    gate.validate(rows)
    ident, tags, first, offset, reps = plan_for(rows, args)
    expected = {(tag, kind, rep) for tag in tags for kind in MEASURED for rep in range(offset, offset + reps)}
    seen, daemons, requests = set(), set(), set()
    by_daemon = collections.Counter()
    cancel_index, warmup, samples, last_clock = 0, False, [], None
    for row in rows[1:]:
        kind, tag = row.get("kind"), row.get("tag")
        if kind == "identity":
            continue
        require(row.get("invocationId") == ident and isinstance(tag, str) and tag in tags, "unbound invocation or tag")
        if kind == "daemon":
            require(tag not in daemons and row.get("ready") is True and passive(row.get("ompEnvironment"))
                    and row.get("ompPolicyLine") == {"policy": "passive", "origin": "inherited"},
                    "daemon PASSIVE startup receipt missing or duplicate")
            daemons.add(tag)
            continue
        require(tag in daemons and kind in MEASURED + ("warmupCancel",), "unknown or pre-launch measurement")
        rep, local = row.get("rep"), row.get("invocationRep")
        require(type(rep) is int and type(local) is int and offset <= rep < offset + reps
                and local == rep - offset, "repetition not bound to plan")
        if kind in CANCELS + ("warmupCancel", "prefillDeadline"):
            rid = row.get("requestId")
            key = (tag, rid)
            require(type(rid) is int and rid >= 0 and key not in requests, "duplicate or invalid stop request identity")
            requests.add(key)
        if kind in CANCELS + ("warmupCancel",):
            ci, di = row.get("cancelIndexInvocation"), row.get("cancelIndexDaemon")
            require(type(ci) is int and type(di) is int and ci == cancel_index and di == by_daemon[tag],
                    "cancel sequence has missing or duplicate marker")
            cancel_index += 1
            by_daemon[tag] += 1
        if kind == "warmupCancel":
            require(not warmup and not seen and tag == first and rep == offset and local == 0
                    and row.get("warmupKind") == "prefillCancel" and row.get("discardFromTiming") is True
                    and row.get("afterMs") == 1500, "not the single predeclared initial warm-up")
            declared = dict(row, kind="prefillCancel")
            require(gate.stop_ok(declared), "warm-up functional failure")
            d2.observe(declared)  # full quiet reconstruction, no p95/max limit on the discarded timing
            warmup = True
        else:
            require(warmup and "discardFromTiming" not in row, "missing warm-up or attempted measured-row discard")
            if kind in ("prefillCancel", "decodeCancel", "streamCancel"):
                require(eq.aligned(row.get("stopCpuObserver")), "measured cancel missing aligned observer receipt")
            key = (tag, kind, rep)
            require(key in expected and key not in seen, "unexpected or repeated measurement")
            seen.add(key)
        # Invalid rows remain represented; no cherry picking or averaging only good rows.
        try:
            other, total, start, end, freq, cpus = load_ticks(row)
            require(last_clock is None or (start >= last_clock[0] and (freq, cpus) == last_clock[1:]),
                    "overlapping or inconsistent host sample windows")
            last_clock = (end, freq, cpus)
            samples.append(((tag, kind), rep, other, total, None))
        except gate.BadInput as exc:
            samples.append(((tag, kind), rep, None, None, str(exc)))
    require(warmup and daemons == tags and seen == expected, "missing warm-up, daemon or required measurements")
    return ident, samples, warmup


def preflight(runs, args):
    """Merge invocation-scoped observations without changing or dropping any row."""
    all_rows = asm.combine(runs)
    gate.verify_installed(all_rows, args)
    invocations, cells, warmups = set(), collections.defaultdict(list), []
    expected = {(f"{label}-ctx{c}-t{t}", kind) for label in args.labels
                for c in CONTEXTS for t in THREADS for kind in MEASURED}
    for rows in runs:
        ident, samples, _ = inspect_run(rows, args)
        require(ident not in invocations, "duplicate invocation ID")
        invocations.add(ident)
        for key, rep, other, total, why in samples:
            if key[1] == "warmupCancel":
                warmups.append({"invocationId": ident, "tag": key[0], "otherTicks": other,
                                "totalTicks": total, "reason": why})
            else:
                cells[key].append((rep, other, total, why))
    report = {}
    for key in sorted(expected | set(cells)):
        samples = cells[key]
        invalid = [{"rep": r, "reason": why} for r, _, _, why in samples if why]
        reps = [r for r, _, _, _ in samples]
        complete = len(reps) == args.reps and set(reps) == set(range(args.reps))
        other = sum(o for _, o, _, why in samples if not why)
        total = sum(t for _, _, t, why in samples if not why)
        # exact integer arithmetic: strictly under 10%, not <= and not rounded.
        ok = key in expected and complete and not invalid and total > 0 and 10 * other < total
        report["/".join(key)] = {"observations": len(samples), "invalid": invalid,
                                  "otherTicks": other, "totalTicks": total, "complete": complete,
                                  "otherCpuPct": 100 * other / total if total and complete and not invalid else None, "eligible": ok}
    ok = bool(runs and set(cells) == expected and all(r["eligible"] for r in report.values())
              and all(not w["reason"] for w in warmups))
    return all_rows, {"classification": "CAMPAIGN_PREREQUISITE_SCREEN_ONLY",
                      "eligible_for_d2_screen": ok, "release_authorized": False,
                      "independent_acceptance": False, "idle_host_attestation": "OPERATOR_ASSERTION_ONLY",
                      "other_cpu_definition": "all-except-measured-daemon", "invocations": len(invocations),
                      "warmups_excluded_from_timing": warmups, "cells": report}


def join_invocations(paths, runs, trace_label):
    joined = []
    for path, run in zip(paths, runs, strict=True):
        traces = gate.load_traces(path, None, run)
        for warm in (r for r in run if r["kind"] == "warmupCancel" and gate.split_tag(r["tag"])[0] == trace_label):
            stage = gate.stages_for(traces.get(warm["tag"], []), warm["requestId"], "prefillCancel")
            require(not stage["incomplete"], "traced warm-up lacks stop/release evidence")
        joined.extend(gate.join(run, traces, trace_label))
    return joined


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--run", action="append", type=Path, required=True, help="completed invocation directory; repeat")
    p.add_argument("--installed-manifest", action="append", required=True, metavar="LABEL=SHA256=MANIFEST")
    p.add_argument("--trace-label", default="newon")
    p.add_argument("--off-label", default="newoff")
    p.add_argument("--reps", type=int, default=30)
    p.add_argument("--preflight-only", action="store_true", help="never evaluate native trace/timing gates")
    a = p.parse_args(argv)
    args = SimpleNamespace(**vars(a), labels=[a.off_label, a.trace_label],
                           hash_labels=[a.off_label, a.trace_label], contexts=list(map(str, CONTEXTS)),
                           threads=list(map(str, THREADS)), require_stream=True)
    try:
        require(args.reps >= 30 and args.trace_label != args.off_label, "full 30+ repetition trace/off matrix required")
        require(len({r.resolve() for r in a.run}) == len(a.run), "duplicate run directory")
        require(all(r.is_dir() and (r / "DONE").is_file() and (r / "DONE").read_text().strip() == "done"
                    for r in a.run), "incomplete invocation directory")
        runs = [asm.read_clean_jsonl(r) for r in a.run]
        rows, report = preflight(runs, args)
        print(json.dumps(report, indent=2, sort_keys=True, allow_nan=False))
        if not report["eligible_for_d2_screen"]:
            return 1
        if a.preflight_only:
            return 0
        # Each daemon's queue IDs restart. Join within originating invocation, not pooled traces.
        joined = join_invocations(a.run, runs, args.trace_label)
        baseline = gate.rules(rows, joined, args)
        timing = d2.screen(rows, args)
        phase = all(d2.trace_ok(row) for row in joined if row["stages"] is not None)
        print("R1-R8", baseline, "timing", timing, "traced unary phase", phase)
        print("Diagnostic only; independent native and release acceptance mandatory.")
        return 0 if baseline and timing and phase else 1
    except (gate.BadInput, ValueError, KeyError, TypeError, OverflowError, OSError, RecursionError) as exc:
        print("REVIEW", exc)
        return 2


if __name__ == "__main__":
    sys.exit(main())
