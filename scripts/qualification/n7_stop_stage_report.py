"""Fail-closed evidence gate for GG-CORE #184 stop-stage measurements.

Input: an output directory of n7_packaged_stop_tail.ps1 (results.jsonl plus
<tag>.err daemon stderr), or --trace FILE: the committed filtered trace
(`N7_STOP_STAGE_TRACE_*.jsonl`, one parsed `gg_core::stop` event per line
with its `tag`). Raw stderr also holds llama.cpp native logs (including the
model path): only `gg_core::stop` JSON lines are ever read, and raw .err
files are never committed.

Output: DESCRIPTIVE statistics (every run, incomplete traces counted and
kept out of the stage columns), then the ACCEPTANCE rules, evaluated on
complete traced runs only. The rules are the ones pre-stated in
N7_STOP_STAGE_TRACE_PLAN.md (Revision 2 F6/F7, audit A2, review C4); none
is stricter:
  R1 no dropped trace lines and no missing required stage in traced runs
  R2 no queued cancel reached the backend (no S3/S4)
  R3 the full matrix is present: every label x config x stop kind has at
     least --reps runs, every traced-label stop was joined, recoveries ran
  R4 every stop ended correctly (explicit error code, cancel ACK + one
     terminal frame, quiesced; queued: both busy requests succeeded) and
     every recovery request succeeded on a live daemon
  R5 S2->S3 <= last_decode_ms + 5 ms (0 + 5 ms for a setup-phase stop) in
     >= 95% of traced running stops; every traced running stop must be timed
     (exactly one S2, S3 and S4) and every running-stop cell represented.
     For a prefillDeadline stop the origin is the deadline instant, not the
     answer: when S2 carries `deadline_lag_ms` the join anchors at
     t(S2) - lag and S3 must follow that anchor (S3 may precede S2 by the
     lag, which is the answering task's scheduling delay, not a backend
     fault). Without the field the legacy S2 anchor applies unchanged.
  R6 trace on/off uncancelled throughput median ratio within 0.97..1.03;
     throughput rows may carry guest contention samples (`guestOtherCpuPct`,
     `daemonCpuPct`, `hostLoad`) which are reported next to the ratio and
     per-rep paired ratios; they never widen the band
  R7 exactly one uncancelled output hash per config across --hash-labels
  R8 (optional --require-stream) each label/config/rep has a real active
     streaming cancel: first text before stop, exactly one ACK and failed
     terminal in either order, no data after ACK/final, no late frame,
     and a conservative CPU-tail upper bound (not an exact stop instant).
     The final no-late-frame read must occur AFTER the CPU-quiescence
     observation; an earlier 350ms timeout does not rule out late output.
Historical nonstreaming R1-R7 evidence remains valid without R8; passing
R8 does NOT substitute for native streaming S1-S4 stop-stage trace joins.
Exit 0 = every rule passes, 1 = a rule failed, 2 = malformed/missing input.
Joins are valid only for the harness as run: one client, one stop at a
time, non-streaming (review N7-R2). Lines dropped at the very end of a
daemon's trace leave no later `dropped` count; R1/R5 then catch them as
missing stages. Duplicate (tag, requestId) rows and settings that would make
a rule vacuous (same on/off label, reps < 1, labels missing) exit 2.

Usage: python -I n7_stop_stage_report.py <out-dir> [--trace FILE] [--results FILE]
       [--labels c1,main,newoff,newon] [--trace-label newon]
       [--off-label newoff] [--hash-labels main,newoff,newon]
       [--contexts 8192,16384] [--threads 0,1,2] [--reps 3] [--rows]
"""

import argparse
import hashlib
import json
import math
import pathlib
import re
import statistics
import sys

STOPS = ("prefillCancel", "prefillDeadline", "decodeCancel", "queuedCancel")
RUNNING = ("prefillCancel", "prefillDeadline", "decodeCancel")
CODES = {"prefillCancel": "cancelled", "decodeCancel": "cancelled",
         "queuedCancel": "cancelled", "prefillDeadline": "deadline_exceeded"}
FRAMES = "cancel_response,inference_response"
APPROVED_MODEL_SHA = "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db"


class BadInput(Exception):
    """Malformed or missing evidence (exit 2)."""



def strict_json(text):
    """Refuse ambiguous evidence rather than silently retaining the last value."""
    def pairs(items):
        obj = {}
        for key, value in items:
            if key in obj:
                raise ValueError("duplicate JSON key")
            obj[key] = value
        return obj

    def finite(value):
        number = float(value)
        if not math.isfinite(number):
            raise ValueError("nonfinite JSON number")
        return number

    def constant(_):
        raise ValueError("non-JSON numeric constant")

    return json.loads(text, object_pairs_hook=pairs, parse_float=finite,
                      parse_constant=constant)


def validate_trace_fields(event):
    """Reject untrusted stage payloads that could corrupt acceptance arithmetic."""
    for field in ("request_id", "queue_id", "last_decode_tokens", "dropped", "unix_ms"):
        value = event.get(field)
        if value is not None and (type(value) is not int or value < 0):
            raise BadInput(f"stop-trace field {field} must be a nonnegative integer")
    for field in ("last_decode_ms", "deadline_lag_ms"):
        value = event.get(field)
        if value is not None and (type(value) not in (int, float)
                                  or not math.isfinite(value) or value < 0):
            raise BadInput(f"stop-trace {field} must be finite and nonnegative")
    for field in ("matched", "stream"):
        if field in event and type(event[field]) is not bool:
            raise BadInput(f"stop-trace field {field} must be boolean")


def parse_err(path):
    events = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            e = strict_json(line)
        except ValueError as exc:
            if "gg_core::stop" in line:
                raise BadInput(f"{path.name}: ambiguous or malformed stop trace") from exc
            continue  # native / eprintln lines are not stop-trace evidence
        if e.get("target") != "gg_core::stop":
            continue
        fields = dict(e.get("fields", {}))
        fields.update(e.get("span", {}) or {})
        try:
            fields["t"] = float(str(e["timestamp"]).strip().rstrip("s"))
        except (KeyError, ValueError, TypeError) as err:
            raise BadInput(f"{path.name}: stop-trace line without a valid timestamp ({err})") from err
        if not math.isfinite(fields["t"]):
            raise BadInput(f"{path.name}: stop-trace timestamp must be finite")
        validate_trace_fields(fields)
        events.append(fields)
    return events


def load_jsonl(path, what):
    if not path.exists():
        raise BadInput(f"missing {what}: {path}")
    rows = []
    for n, line in enumerate(path.read_text(encoding="utf-8-sig").splitlines(), 1):
        if not line.strip():
            continue
        try:
            rows.append(strict_json(line))
        except ValueError as e:
            raise BadInput(f"{path.name}:{n}: not JSON ({e})") from e
    if not rows:
        raise BadInput(f"empty {what}: {path}")
    return rows


def load_traces(out, trace_file, rows):
    if trace_file:
        traces = {}
        for e in load_jsonl(pathlib.Path(trace_file), "trace file"):
            if not isinstance(e, dict) or not {"tag", "message", "t"} <= e.keys():
                raise BadInput(f"trace event without tag/message/t: {e}")
            if (isinstance(e["t"], bool) or not isinstance(e["t"], (int, float))
                    or not math.isfinite(e["t"])):
                raise BadInput(f"trace event without finite numeric t: {e}")
            validate_trace_fields(e)
            traces.setdefault(e["tag"], []).append(e)
        return traces
    tags = {r["tag"] for r in rows if r.get("kind") in STOPS}
    return {t: parse_err(out / f"{t}.err") for t in tags if (out / f"{t}.err").exists()}


def validate(rows):
    seen = set()
    for r in rows:
        if not isinstance(r, dict) or "kind" not in r:
            raise BadInput(f"row without kind: {r}")
        if r["kind"] in STOPS + ("throughput", "recover", "streamCancel"):
            if not isinstance(r.get("tag"), str) or r["tag"].count("-") < 2:
                raise BadInput(f"row with malformed tag: {r}")
        if r["kind"] in STOPS + ("throughput", "recover", "streamCancel") and (type(r.get("rep")) is not int or r["rep"] < 0):
            raise BadInput(f"measurement row without nonnegative integer repetition: {r}")
        if r["kind"] in STOPS + ("streamCancel",) and (type(r.get("requestId")) is not int or r["requestId"] < 0):
            raise BadInput(f"stop row without integer requestId: {r}")
        if r["kind"] in STOPS + ("streamCancel",):
            key = (r["tag"], r["requestId"])
            if key in seen:
                raise BadInput(f"duplicate stop row for {key}")
            seen.add(key)
        if r["kind"] == "throughput" and r.get("ok"):
            ms = r.get("ms")
            if type(ms) not in (int, float) or not math.isfinite(ms) or ms <= 0:
                raise BadInput(f"throughput row without positive finite ms: {r}")
        if r["kind"] == "throughput":
            for field in ("guestOtherCpuPct", "daemonCpuPct"):
                contention_pct(r, field)  # optional; malformed when present and not a finite percentage


def runtime_inventory(entries):
    if not isinstance(entries, list):
        raise BadInput("missing runtime inventory")
    out = {}
    for entry in entries:
        if not isinstance(entry, dict):
            raise BadInput("invalid runtime entry")
        name, digest, size = (entry.get(k) for k in ("path", "sha256", "size"))
        if (not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9._-]+", name)
                or name.casefold() in out or not isinstance(digest, str)
                or not re.fullmatch(r"[0-9a-f]{64}", digest)
                or type(size) is not int or size <= 0):
            raise BadInput("invalid or duplicate runtime entry")
        out[name.casefold()] = (digest, size)
    return out


def verify_installed(rows, a):
    pins = {}
    for item in a.installed_manifest:
        parts = item.split("=", 2)
        if len(parts) != 3:
            raise BadInput("expected LABEL=SHA256=MANIFEST")
        label, digest, path = parts
        if label not in a.labels or label in pins or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise BadInput("invalid or duplicate manifest pin")
        try:
            raw = pathlib.Path(path).read_bytes()
            if hashlib.sha256(raw).hexdigest() != digest:
                raise BadInput("manifest pin mismatch")
            doc = strict_json(raw)
        except (OSError, ValueError) as exc:
            raise BadInput("invalid manifest input") from exc
        if (not isinstance(doc, dict) or doc.get("schema") != "gg-core-offline-package/v1"
                or doc.get("name") != "GG-CORE" or doc.get("target") != "windows-x86_64"
                or not isinstance(doc.get("commit"), str)
                or not re.fullmatch(r"[0-9a-f]{40}", doc["commit"])
                or not isinstance(doc.get("files"), list)):
            raise BadInput("invalid package identity")
        entries = doc["files"]
        if any(not isinstance(e, dict) or not isinstance(e.get("path"), str) for e in entries):
            raise BadInput("invalid manifest entry")
        inventory = runtime_inventory([e for e in entries if
                                       e["path"].lower() == "gg-core-cli.exe"
                                       or e["path"].lower().endswith(".dll")])
        required = {"gg-core-cli.exe", "msvcp140.dll", "vcomp140.dll",
                    "vcruntime140.dll", "vcruntime140_1.dll"}
        if not required <= inventory.keys():
            raise BadInput("missing required app-local files")
        pins[label] = (digest, doc["commit"], inventory)
    if set(pins) != set(a.labels):
        raise BadInput("every label requires a trusted pin")
    if pins[a.trace_label] != pins[a.off_label]:
        raise BadInput("trace on/off package mismatch")
    seen = set()
    for row in rows:
        if row.get("kind") != "identity":
            continue
        label = row.get("label")
        if not isinstance(label, str) or label not in pins or label in seen:
            raise BadInput("unexpected or duplicate identity receipt")
        seen.add(label)
        digest, producer, expected = pins[label]
        if (row.get("custody") != "pinned-installed-package"
                or row.get("manifest_sha256") != digest
                or row.get("producer") != producer
                or row.get("exe_sha256") != expected["gg-core-cli.exe"][0]
                or row.get("model_sha256") != APPROVED_MODEL_SHA
                or row.get("trace_enabled") is not (label == a.trace_label)
                or runtime_inventory(row.get("runtime_files")) != expected):
            raise BadInput("installed receipt identity mismatch")
    if seen != set(pins):
        raise BadInput("missing installed identity receipt")


def split_tag(tag):
    label, ctx, threads = tag.rsplit("-", 2)
    return label, f"{ctx}-{threads}"


def to_unix(events, t):
    s0 = [e for e in events if e.get("message") == "stop trace started"]
    return round(s0[0]["unix_ms"] + (t - s0[0]["t"]) * 1000, 1) if s0 else None


def stages_for(events, request_id, kind):
    """Join one single-client, non-streaming stop; refuse impossible chronology."""
    msg = lambda e, m: e.get("message") == m and e.get("stream") is not True
    s1 = [e for e in events if msg(e, "cancel request received") and e.get("request_id") == request_id]
    s2 = [e for e in events if msg(e, "stop answered to caller") and e.get("request_id") == request_id]
    if len(s2) != 1:
        return {"incomplete": True, "missing": "S2" if not s2 else "duplicate S2", "queued_reached_backend": False}
    qid, t2 = s2[0].get("queue_id"), s2[0]["t"]
    # Stop origin. An explicit cancel is signalled by the answering task, so
    # S2 causally precedes the backend's observation. A daemon-side deadline
    # is a wall-clock instant that the answering task (after its timer wakes
    # and it is scheduled) and the backend checkpoint observe independently:
    # S3 may precede S2 by the answer's lag. A daemon that reports that lag
    # (`deadline_lag_ms` on S2) lets the join anchor at the deadline instant
    # itself; without it the legacy S2 anchor stays (no silent widening).
    anchor, anchor_kind = t2, "answer"
    lag = s2[0].get("deadline_lag_ms")
    if kind == "prefillDeadline" and lag is not None:
        anchor, anchor_kind = t2 - lag / 1000, "daemon_deadline"
    elif kind == "prefillDeadline":
        anchor_kind = "answer_legacy"
    # No one-second lookback: a prior S3 cannot demonstrate a later stop.
    s3 = [e for e in events if msg(e, "backend stop observed") and e.get("queue_id") == qid]
    s4 = [e for e in events if msg(e, "worker released after stop") and e.get("queue_id") == qid]
    row = {"queue_id": qid, "kind": s2[0].get("kind"), "n_s3": len(s3), "n_s4": len(s4),
           "anchor": anchor_kind}
    if s1:
        row["ack_ms"] = round((t2 - s1[0]["t"]) * 1000, 2)
    if s3:
        row.update(observe_ms=round((s3[0]["t"] - anchor) * 1000, 1), phase=s3[0].get("phase"),
                   last_decode_ms=s3[0].get("last_decode_ms"), last_decode_tokens=s3[0].get("last_decode_tokens"))
    if s3 and s4:
        row["release_ms"] = round((s4[0]["t"] - s3[0]["t"]) * 1000, 1)
    if s4:
        row["s4_unix_ms"] = to_unix(events, s4[0]["t"])
    any_drop = max((e.get("dropped", 0) for e in events), default=0) > 0
    reached = kind == "queuedCancel" and bool(s3 or s4)
    no_s3 = kind != "queuedCancel" and len(s3) != 1
    no_s4 = kind != "queuedCancel" and len(s4) != 1
    explicit = kind != "prefillDeadline"
    no_s1 = explicit and (len(s1) != 1 or s1[0].get("matched") is not True)
    wrong_kind = s2[0].get("kind") != CODES[kind] or not isinstance(qid, int)
    bad_order = (explicit and len(s1) == 1 and s1[0]["t"] > t2
                 or len(s3) == 1 and s3[0]["t"] < anchor
                 or len(s3) == 1 and len(s4) == 1 and s4[0]["t"] < s3[0]["t"])
    row["incomplete"] = bool(any_drop or no_s1 or no_s3 or no_s4 or reached or bad_order or wrong_kind)
    row["missing"] = ("dropped lines" if any_drop else "invalid S1" if no_s1
                      else "stage order" if bad_order else "kind or queue" if wrong_kind
                      else "S3" if no_s3 else "S4" if no_s4 else None)
    row["queued_reached_backend"] = reached
    return row


def stage_offsets(row, stages):
    """Descriptive cross-clock estimates only. Never adjust a gate or clip a negative."""
    origin, release = row.get("tailClockOriginUnixMs"), stages.get("s4_unix_ms")
    if type(origin) is not int or release is None:
        return
    elapsed, wall = row.get("cpuObservationStartMs"), row.get("cpuObservationStartUnixMs")
    if type(elapsed) is int and type(wall) is int:
        stages["origin_residual_ms"] = wall - elapsed - origin
    for field, label in (("tailWallMs", "last_activity"), ("confirmedQuietMs", "quiet")):
        value = row.get(field)
        if type(value) not in (int, float) or value < 0:
            continue
        if label == "quiet" and row.get("quiesced") is not True:
            continue
        stages[f"s4_to_{label}_ms"] = round((origin - release) + value, 1)


def join(rows, traces, trace_label):
    joined = []
    for r in rows:
        if r.get("kind") not in STOPS:
            continue
        st = None
        if split_tag(r["tag"])[0] == trace_label:
            st = stages_for(traces.get(r["tag"], []), r["requestId"], r["kind"])
            stage_offsets(r, st)
        joined.append({**r, "stages": st})
    return joined


def pct(values, q):
    values = sorted(v for v in values if v is not None)
    return values[max(0, min(len(values) - 1, round(q * (len(values) - 1))))] if values else None


def describe(joined):
    print("DESCRIPTIVE (all runs; stage columns from complete traces only)")
    print("label kind config n tail_p50 tail_p95 tail_max incomplete observe_max last_decode_max release_max s4_to_quiet_max s4_to_last_activity_min s4_to_quiet_min origin_residual_abs_max")
    groups = {}
    for j in joined:
        label, cfg = split_tag(j["tag"])
        groups.setdefault((label, j["kind"], cfg), []).append(j)
    for (label, kind, cfg), js in sorted(groups.items()):
        tails = [j.get("tailWallMs") for j in js]
        st = [j["stages"] for j in js if j["stages"]]
        ok = [s for s in st if not s["incomplete"]]
        col = lambda k: max((s[k] for s in ok if s.get(k) is not None), default=None)
        def minimum(key):
            return min((s[key] for s in ok if key in s), default=None)
        residual = max((abs(s["origin_residual_ms"]) for s in ok if "origin_residual_ms" in s), default=None)
        print(label, kind, cfg, len(js), pct(tails, .5), pct(tails, .95), max((t for t in tails if t is not None), default=None),
              len(st) - len(ok), col("observe_ms"), col("last_decode_ms"), col("release_ms"), col("s4_to_quiet_ms"),
              minimum("s4_to_last_activity_ms"), minimum("s4_to_quiet_ms"), residual)


def stop_ok(j):
    if j.get("errorCode") != CODES[j["kind"]]:
        return False
    if j["kind"] != "prefillDeadline" and j.get("frames") != FRAMES:
        return False
    if j["kind"] == "queuedCancel":
        return j.get("busyOk") == 2
    return j.get("quiesced") is True


def r3_matrix(joined, rows, a, configs):
    """Require exactly one record for each declared label/config/kind/rep."""
    expected = {(l, c, k, rep) for l in a.labels for c in configs
                for k in (*STOPS, "throughput", "recover") for rep in range(a.reps)}
    counts = {}
    for r in rows:
        if r["kind"] not in (*STOPS, "throughput", "recover"):
            continue
        l, c = split_tag(r["tag"])
        key = (l, c, r["kind"], r.get("rep"))
        counts[key] = counts.get(key, 0) + 1
    missing = expected - set(counts)
    extra = set(counts) - expected
    duplicate = {k for k, n in counts.items() if n != 1}
    traced = sum(1 for j in joined if j["stages"] is not None)
    required_traced = len(configs) * a.reps * len(STOPS)
    ok = not (missing or extra or duplicate) and traced == required_traced
    detail = (f"missing {sorted(map(str, missing))[:6]}; "
              f"extra {sorted(map(str, extra))[:6]}; "
              f"duplicate {sorted(map(str, duplicate))[:6]}; "
              f"traced {traced}/{required_traced}")
    return ok, detail


def r5_observe(traced, joined, a, configs):
    running = [j for j in joined if j["stages"] is not None and j["kind"] in RUNNING]
    timed = [(j, j["stages"]) for j in running if not j["stages"]["incomplete"] and "observe_ms" in j["stages"]]
    # A setup-phase stop had no decode in flight: it must be observed within 0 + 5 ms.
    within = sum(1 for _, s in timed if s["observe_ms"] <= (s.get("last_decode_ms") or 0) + 5)
    cells = {(split_tag(j["tag"])[1], j["kind"]) for j, _ in timed}
    need = {(c, k) for c in configs for k in RUNNING}
    ok = bool(timed) and len(timed) == len(running) and not (need - cells) and within >= 0.95 * len(timed)
    return ok, (f"{within}/{len(timed)} within; {len(running) - len(timed)} traced running stops untimed; "
                f"cells without a timed stop: {sorted(need - cells)[:4]}")


def contention_pct(row, field):
    """A recorded CPU-share sample in percent, or None when the harness did not record one."""
    value = row.get(field)
    if value is None:
        return None
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise BadInput(f"throughput row {field} must be a finite nonnegative number")
    return value


def contention_detail(on_rows, off_rows):
    """Paired per-rep ratios and recorded guest/host contention for one config.

    Interleaved per-rep measurement (harness revision 3) makes rep k of the
    trace-on daemon a near-neighbour of rep k of the trace-off daemon, so the
    paired ratios expose drift that a median hides. Contention is reported,
    never used to relax R6: a contended run is a visibly contended run.
    """
    by_rep = lambda rows: {r.get("rep"): r for r in rows if type(r.get("rep")) is int}
    on, off = by_rep(on_rows), by_rep(off_rows)
    pairs = [on[k]["ms"] / off[k]["ms"] for k in sorted(on) if k in off and off[k]["ms"]]
    other = [contention_pct(r, "guestOtherCpuPct") for r in on_rows + off_rows]
    other = [v for v in other if v is not None]
    hosts = sorted({str(r["hostLoad"]) for r in on_rows + off_rows if r.get("hostLoad") is not None})
    out = ""
    if pairs:
        out += "(pairs " + ",".join(f"{p:.3f}" for p in pairs) + ")"
    if other:
        out += f"(guestOtherCpu max {max(other):.1f}%)"
    if hosts:
        out += "(host " + ";".join(hosts[:3]) + ")"
    return out


def throughput(rows, a, configs):
    tp = {}
    for r in rows:
        if r.get("kind") == "throughput":
            label, cfg = split_tag(r["tag"])
            tp.setdefault(cfg, {}).setdefault(label, []).append(r)
    ratios, hashes, short, contention = {}, {}, [], {}
    for cfg in configs:
        for l in sorted({a.trace_label, a.off_label, *a.hash_labels}):
            good = [r for r in tp.get(cfg, {}).get(l, []) if r.get("ok") and r.get("outputSha")]
            if len(good) < a.reps:
                short.append(f"{cfg}/{l}={len(good)}")
        on_rows = [r for r in tp.get(cfg, {}).get(a.trace_label, []) if r.get("ok")]
        off_rows = [r for r in tp.get(cfg, {}).get(a.off_label, []) if r.get("ok")]
        on = [r["ms"] for r in on_rows]
        off = [r["ms"] for r in off_rows]
        ratios[cfg] = statistics.median(on) / statistics.median(off) if on and off else None
        hashes[cfg] = {r.get("outputSha") for l in a.hash_labels for r in tp.get(cfg, {}).get(l, [])}
        contention[cfg] = contention_detail(on_rows, off_rows)
    r6 = not short and all(v is not None and 0.97 <= v <= 1.03 for v in ratios.values())
    r7 = not short and all(len(h) == 1 and None not in h for h in hashes.values())
    d6 = " ".join(f"{c}={'none' if v is None else f'{v:.3f}'}{contention[c]}" for c, v in ratios.items())
    if short:
        d6 += f"; throughput rows short: {short[:6]}"
    d7 = " ".join(f"{c}={sorted(map(str, h))}" for c, h in hashes.items())
    if short:
        d7 += f"; throughput rows short: {short[:6]}"
    return (r6, d6), (r7, d7)


def r8_stream(rows, a, configs):
    """Fail-closed real-stream receipt matrix; no fabricated trace claims."""
    expected = {(label, cfg, rep) for label in a.labels for cfg in configs
                for rep in range(a.reps)}
    seen = {}
    invalid = []
    for row in rows:
        if row.get("kind") != "streamCancel":
            continue
        label, cfg = split_tag(row["tag"])
        key = (label, cfg, row["rep"])
        seen[key] = seen.get(key, 0) + 1
        def integer(name, value):
            return type(value) is int and value == row.get(name)
        def ms(name):
            value = row.get(name)
            return (type(value) in (int, float) and math.isfinite(value)
                    and value >= 0)
        # Receipts require actual generated TEXT before cancel, not merely
        # an idle queue cancellation. Positive and negative evidence are
        # explicit: ACK exactly once, failed terminal exactly once, no
        # output after ACK, no late frames, no unexpected IDs/frames, and
        # measured CPU stop. All timing comes from the same cancel stopwatch.
        ok = (
            row.get("started") is True
            and integer("prefixFrames", row.get("prefixFrames"))
            and row["prefixFrames"] >= 1
            and ms("firstTextMs")
            and row.get("ack") is True
            and integer("ackCount", 1)
            and integer("terminalCount", 1)
            # Terminal may race ahead of ACK on the same connection.
            and isinstance(row.get("terminalError"), str)
            and "cancel" in row["terminalError"].lower()
            and integer("lateFrames", 0)
            and integer("dataAfterAck", 0)
            and integer("dataAfterFinal", 0)
            and integer("unexpectedFrames", 0)
            and row.get("readOutcome") == "OK"
            and row.get("postTerminalRead") == "TIMEOUT"
            # Old receipts checked for late frames before native work had
            # necessarily quiesced. They cannot certify a post-quiescence drain.
            and row.get("postTerminalProbePhase") == "afterQuiescence"
            and row.get("quiesced") is True
            and ms("ackMs") and ms("terminalMs") and ms("tailWallMs")
            and row.get("tailBound") == "conservativeUpperBound"
            and ms("cpuObservationStartMs")
            and row["tailWallMs"] >= row["cpuObservationStartMs"]
            and type(row.get("stopSentUnixMs")) is int
            and row["stopSentUnixMs"] > 0
            and type(row.get("tailClockOriginUnixMs")) is int
            and row["tailClockOriginUnixMs"] == row["stopSentUnixMs"]
            and type(row.get("cpuObservationStartUnixMs")) is int
            and row["cpuObservationStartUnixMs"] >= row["stopSentUnixMs"]
        )
        if not ok:
            invalid.append(str(key))
    missing = expected - set(seen)
    extra = set(seen) - expected
    duplicates = {key for key, count in seen.items() if count != 1}
    ok = not (missing or extra or duplicates or invalid)
    detail = (f"qualified {len(expected) - len(missing) - len(duplicates) - len(invalid)}/{len(expected)}; "
              f"missing {sorted(map(str, missing))[:6]}; "
              f"unexpected {sorted(map(str, extra))[:6]}; "
              f"duplicate {sorted(map(str, duplicates))[:6]}; "
              f"invalid {invalid[:6]}")
    return ok, detail


def rules(rows, joined, a):
    configs = [f"ctx{c}-t{t}" for c in a.contexts for t in a.threads]
    traced = [j["stages"] for j in joined if j["stages"] is not None]
    bad_stops = [f"{j['tag']}/{j['kind']}/rep{j.get('rep')}" for j in joined if not stop_ok(j)]
    bad_recov = [r["tag"] for r in rows if r.get("kind") == "recover" and not (r.get("ok") and r.get("alive"))]
    incomplete = [s for s in traced if s["incomplete"]]
    reached = [s for s in traced if s["queued_reached_backend"]]
    r6, r7 = throughput(rows, a, configs)
    results = [
        ("R1 no dropped lines or missing stages in traced runs", not incomplete,
         f"{len(incomplete)} incomplete of {len(traced)} traced"),
        ("R2 no queued cancel reached the backend", not reached, f"{len(reached)} reached"),
        ("R3 full matrix present and traced", *r3_matrix(joined, rows, a, configs)),
        ("R4 every stop and recovery correct", not bad_stops and not bad_recov,
         f"bad stops {bad_stops[:6]}; bad recoveries {bad_recov[:6]}"),
        ("R5 S2->S3 <= last_decode_ms + 5 ms in >= 95% of timed stops", *r5_observe(traced, joined, a, configs)),
        ("R6 trace on/off throughput median ratio within 0.97..1.03", *r6),
        ("R7 one uncancelled output hash per config across hash labels", *r7),
    ]
    if a.require_stream:
        results.append(("R8 real active streaming cancel/no late frames/CPU quiescence",
                        *r8_stream(rows, a, configs)))
    print("\nACCEPTANCE (complete traced runs only)")
    for name, ok, detail in results:
        print(f"{'PASS' if ok else 'FAIL'} {name}: {detail}")
    return all(ok for _, ok, _ in results)


def args_of(argv):
    p = argparse.ArgumentParser()
    p.add_argument("out")
    p.add_argument("--trace")
    p.add_argument("--results", help="results JSONL (default <out>/results.jsonl)")
    p.add_argument("--labels", default="c1,main,newoff,newon")
    p.add_argument("--trace-label", default="newon")
    p.add_argument("--off-label", default="newoff")
    p.add_argument("--hash-labels", default="main,newoff,newon")
    p.add_argument("--contexts", default="8192,16384")
    p.add_argument("--threads", default="0,1,2")
    p.add_argument("--reps", type=int, default=3)
    p.add_argument("--rows", action="store_true")
    p.add_argument("--require-stream", action="store_true",
                   help="require qualified active streaming cancel for every matrix cell")
    p.add_argument("--installed-manifest", action="append", default=[],
                   metavar="LABEL=SHA256=MANIFEST")
    a = p.parse_args(argv)
    if a.installed_manifest:
        a.require_stream = True
    a.labels, a.hash_labels = a.labels.split(","), a.hash_labels.split(",")
    a.contexts, a.threads = a.contexts.split(","), a.threads.split(",")
    return a


def check_args(a):
    """Settings that would make a rule vacuous are malformed input (review N7-R1 finding 3)."""
    if a.trace_label == a.off_label:
        raise BadInput("--trace-label and --off-label must differ")
    if a.reps < 1:
        raise BadInput("--reps must be >= 1")
    if not {a.trace_label, a.off_label} <= set(a.hash_labels):
        raise BadInput("--hash-labels must include the trace-on and trace-off labels")
    if not {a.trace_label, a.off_label, *a.hash_labels} <= set(a.labels):
        raise BadInput("--labels must include the trace, off and hash labels")
    if not all(a.contexts) or not all(a.threads):
        raise BadInput("--contexts/--threads must not be empty")


def main(argv):
    a = args_of(argv)
    try:
        check_args(a)
        out = pathlib.Path(a.out)
        rows = load_jsonl(pathlib.Path(a.results) if a.results else out / "results.jsonl", "results")
        validate(rows)
        if a.installed_manifest:
            verify_installed(rows, a)
        joined = join(rows, load_traces(out, a.trace, rows), a.trace_label)
    except BadInput as e:
        print(f"MALFORMED INPUT: {e}")
        return 2
    if a.rows:
        for j in joined:
            print(json.dumps({k: j.get(k) for k in ("tag", "kind", "rep", "tailWallMs", "errorCode", "busyOk", "quiesced", "stages")}))
    print("MODE: " + ("PINNED INSTALLED RECEIPTS" if a.installed_manifest
                      else "HISTORICAL/DIAGNOSTIC ONLY (not installed acceptance)"))
    describe(joined)
    passed = rules(rows, joined, a)
    print(f"\nVERDICT: {'PASS' if passed else 'FAIL'}")
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
