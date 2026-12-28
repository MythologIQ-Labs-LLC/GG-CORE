"""Independent offline integrity checker for #321 collector directories.

All files are untrusted. A separately retained raw receipt-index SHA-256 and
the four original input pins are required. Integrity is not native attestation:
the planned cache labels, claimed host/model identity, and synthetic results
remain unqualified. No IPC connections, subprocesses, or model execution.
"""
import argparse
import os
from pathlib import Path
import re
import stat
import sys

import paired_custody as c

INDEX = "receipt-index.json"
ROOT = {"collection.json", "captures.json", "report.json", "result.json"}
CELL = re.compile(r"[0-9a-f]{32}\.(observation|capture|exchange)\.json\Z")
MAX_FILES = 4 + 3 * 512
MAX_TOTAL = 128 * 1024**2
MAX_CELL_FILE = 128 * 1024
CACHE = "PLANNED_LABELS_ONLY_NOT_OBSERVED"
TRANSPORTS = ("AF_UNIX", "WINDOWS_NAMED_PIPE_BROKER")


def ordinary(info, directory=False):
    mode_ok = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)
    # Refuse Windows junctions and other reparse points as well as POSIX links.
    reparse = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
    return mode_ok and not getattr(info, "st_file_attributes", 0) & reparse


def inventory(root):
    c.require(ordinary(root.lstat(), directory=True), "not an ordinary evidence directory")
    names = set()
    with os.scandir(root) as entries:
        for entry in entries:
            name = entry.name
            c.require(len(names) <= MAX_FILES and (name == INDEX or name in ROOT or CELL.fullmatch(name)),
                      "unexpected or excessive evidence entries")
            c.require(ordinary(entry.stat(follow_symlinks=False)), "not an ordinary evidence file")
            names.add(name)
    c.require(ROOT <= names, "missing root evidence files")
    return names


def read_file(root, name, limit):
    path = root / name
    before = path.lstat()
    c.require(ordinary(before) and before.st_size <= limit, "invalid evidence file type or size")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
    # NONBLOCK prevents a raced replacement with a FIFO causing an open stall.
    flags |= getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(path, flags), "rb") as f:
        opened = os.fstat(f.fileno())
        c.require(ordinary(opened) and os.path.samestat(before, opened), "evidence file identity changed")
        raw = f.read(limit+1)
        after = os.fstat(f.fileno())
        c.require(len(raw) <= limit and len(raw) == opened.st_size == after.st_size
                  and opened.st_mtime_ns == after.st_mtime_ns, "evidence file changed during read")
    c.require(os.path.samestat(after, path.lstat()), "evidence file replaced during read")
    return raw


def file_limit(name):
    return MAX_CELL_FILE if CELL.fullmatch(name) else c.MAX_BYTES


def seal(root, written):
    """Generate the index contents from digests recorded at actual writes."""
    names = inventory(root)
    c.require(INDEX not in names and names == set(written), "unsealed file roster mismatch")
    records, total = {}, 0
    for name in sorted(names):
        raw = read_file(root, name, min(file_limit(name), MAX_TOTAL-total))
        total += len(raw)
        sha = c.hash_bytes(raw)
        c.require(sha == written[name], "file changed before sealing")
        records[name] = {"bytes": len(raw), "sha256": sha}
    return {"schema": "gg-core-321-receipt-index-v1", "files": records}


def strict(raw):
    value = c.exact_json(raw)
    c.require(c.canonical(value) == raw, "noncanonical receipt JSON")
    return value


def snapshot(root, index_sha):
    c.require(c.digest(index_sha), "independent receipt index pin required")
    names = inventory(root)
    c.require(INDEX in names, "unsealed collection")
    raw = read_file(root, INDEX, MAX_CELL_FILE*2)
    c.require(c.hash_bytes(raw) == index_sha, "receipt index digest mismatch")
    index = strict(raw)
    c.require(isinstance(index, dict) and set(index) == {"schema", "files"}
              and index["schema"] == "gg-core-321-receipt-index-v1"
              and isinstance(index["files"], dict) and set(index["files"]) == names-{INDEX},
              "receipt index roster mismatch")
    files, total = {}, 0
    for name, record in index["files"].items():
        c.require(isinstance(record, dict) and set(record) == {"bytes", "sha256"}
                  and c.integer(record["bytes"], 1, file_limit(name))
                  and c.digest(record["sha256"]), "invalid receipt file record")
        total += record["bytes"]
        c.require(total <= MAX_TOTAL, "evidence bundle exceeds byte limit")
        file_bytes = read_file(root, name, record["bytes"])
        c.require(len(file_bytes) == record["bytes"] and c.hash_bytes(file_bytes) == record["sha256"],
                  "receipt file digest mismatch")
        files[name] = file_bytes
    c.require(inventory(root) == names, "evidence roster changed during verification")
    return files


def manifest(plan_sha, profile_sha, spec_sha, transport):
    return {"schema": "gg-core-321-collector-v1", "plan_sha256": plan_sha,
            "profile_sha256": profile_sha, "settings_sha256": spec_sha,
            "client_clock": "monotonic-ns-first-nonempty-sanitized-text",
            "cache_state": "NOT_OBSERVED", "native_identity": "NOT_ATTESTED",
            "native_prefill": "NOT_OBSERVED", "native_peak_working_set": "NOT_OBSERVED",
            "release_authorized": False, "transport": transport, "status": "HOLD"}


def result(outcome, bundle_sha, count, scheduled):
    return {"outcome": outcome, "captures_sha256": bundle_sha,
            "observed_cells": count, "scheduled_cells": scheduled, "status": "HOLD"}


def report_for(panel, ps, profile, fs, plan, plan_sha, bundle, transport):
    checked = c.check(panel, ps, profile, fs, plan, plan_sha, bundle)
    checked.update(cache_conditions=CACHE,
                   client_latency="first-nonempty-sanitized-text-not-native-TTFT",
                   transport=transport)
    return checked


def verify(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha, root, index_sha):
    # Import at verification time, not at collector import time. Reuse exact
    # collector limits and input validation rather than a second plan grammar.
    import paired_collect as collector

    ids = collector.validate(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha)
    files = snapshot(root, index_sha)
    collection = strict(files["collection.json"])
    c.require(isinstance(collection, dict) and collection.get("transport") in TRANSPORTS
              and files["collection.json"] == c.canonical(manifest(plan_sha, fs, spec_sha, collection["transport"])),
              "collection manifest mismatch")
    transport = collection["transport"]
    bundle = strict(files["captures.json"])
    checked = report_for(panel, ps, profile, fs, plan, plan_sha, bundle, transport)
    c.require(c.canonical(checked) == files["report.json"], "report differs from recomputation")
    captures = bundle["captures"]
    c.require(len(captures) <= len(ids), "capture count exceeds plan")
    cases = {case["case_sha256"]: case for case in panel["cases"]}
    roster = {"model_id": spec["model_id"], "handle_id": spec["handle_id"],
              "state": "ready", "format": "gguf"}
    names, stopped = set(ROOT), False
    for index, cap in enumerate(captures):
        cell, rid = plan["schedule"][index], ids[index]
        tag = cell["tag"]
        c.require(not stopped and cap["tag"] == tag, "capture is not a serial plan prefix")
        observation, capture, exchange = (tag + "." + part + ".json"
                                         for part in ("observation", "capture", "exchange"))
        names.update((observation, capture, exchange))
        c.require(names <= set(files), "per-cell evidence missing")
        prompt = cases[cell["case_sha256"]]["arms"][cell["arm"]][0]["content"]
        expected = {"tag": tag, "request_id": rid, "cache_label": cell["cache"],
                    "cache_state": "NOT_OBSERVED", "model": roster,
                    "prompt_sha256": c.hash_bytes(prompt.encode("utf-8"))}
        c.require(files[observation] == c.canonical(expected)
                  and cap["cache_evidence_sha256"] == c.hash_bytes(files[observation]),
                  "observation identity or cache declaration mismatch")
        c.require(files[capture] == c.canonical(cap), "capture differs from its index")
        c.require(len(cap["stdout_text"].encode("utf-8")) <= collector.MAX_TEXT
                  and cap["exit_code"] in (0, 1)
                  and all(cap[k] is None for k in ("prefill_before_ns", "prefill_after_ns",
                           "phase_evidence_sha256", "peak_working_set_bytes", "peak_sample_sha256"))
                  and cap["phase_serial_attested"] is False,
                  "unsupported collector measurement or outcome")
        record = strict(files[exchange])
        c.require(isinstance(record, dict) and set(record) == {"frames", "usage", "request_id", "post_roster"}
                  and type(record["request_id"]) is int and record["request_id"] == rid
                  and c.integer(record["frames"], 0, collector.MAX_FRAMES+1)
                  and record["post_roster"] in ("MATCHED", "NOT_CHECKED", "UNVERIFIED"),
                  "invalid exchange receipt")
        usage = record["usage"]
        if usage is not None:
            c.require(isinstance(usage, dict) and set(usage) == {"prompt_tokens", "completion_tokens", "finish_reason"}
                      and c.integer(usage["prompt_tokens"], 1)
                      and c.integer(usage["completion_tokens"], 1, profile["output_limit"])
                      and usage["finish_reason"] in ("stop", "length") and record["frames"] > 0,
                      "invalid exchange terminal usage")
        if cap["exit_code"] == 0:
            term = c.parse_terminal(cap["terminal_lines"], tag, profile["output_limit"])
            c.require(usage == term and record["frames"] <= collector.MAX_FRAMES
                      and not cap["truncated"], "terminal/exchange mismatch")
            stopped = usage["prompt_tokens"] != cell["expected_prompt_tokens"]
            c.require(record["post_roster"] == ("NOT_CHECKED" if stopped else "MATCHED"),
                      "post-request roster custody mismatch")
        else:
            stopped = True
            c.require(not cap["terminal_lines"] and cap["failure_code"] in
                      ("process-error", "deadline", "cancelled", "interrupted"),
                      "unexpected collector failure terminal")
            if record["post_roster"] == "UNVERIFIED":
                c.require(usage is not None and usage["prompt_tokens"] == cell["expected_prompt_tokens"]
                          and cap["failure_code"] == "process-error" and not cap["truncated"]
                          and record["frames"] <= collector.MAX_FRAMES and bool(cap["stdout_text"])
                          and cap["first_byte_ns"] is not None,
                          "invalid post-request roster failure")
            else:
                c.require(record["post_roster"] == "NOT_CHECKED" and usage is None,
                          "failed exchange cannot claim verified roster or usage")
    c.require(names == set(files), "orphan or unreferenced per-cell evidence")
    outcome = strict(files["result.json"])
    c.require(isinstance(outcome, dict) and outcome.get("outcome") in ("complete", "stopped")
              and files["result.json"] == c.canonical(result(outcome["outcome"], c.hash_bytes(files["captures.json"]),
                                    len(captures), len(ids))), "collection result mismatch")
    c.require(outcome["outcome"] != "complete" or (not stopped and len(captures) == len(ids)),
              "complete claim with missing or stopped cells")
    return {"schema": "gg-core-321-receipt-verification-v1", "status": "HOLD",
            "receipt_index_sha256": index_sha, "integrity_verified": True,
            "campaign_outcome": outcome["outcome"], "observed_cells": len(captures),
            "scheduled_cells": len(ids), "files": len(files), "transport": transport,
            "cache_conditions": CACHE, "native_identity": "NOT_ATTESTED",
            "external_comparator": "NOT_RUN", "evidence_attested": False, "release_authorized": False}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("panel", "profile", "plan", "settings"):
        parser.add_argument("--"+name, type=Path, required=True)
        parser.add_argument("--"+name+"-sha256", required=True)
    parser.add_argument("--collection", type=Path, required=True)
    parser.add_argument("--index-sha256", required=True)
    args = parser.parse_args(argv)
    try:
        values = []
        for name in ("panel", "profile", "plan", "settings"):
            pin = getattr(args, name+"_sha256")
            values.extend((c.exact_json(c.pinned(getattr(args, name), pin)), pin))
        report = verify(*values, args.collection, args.index_sha256)
        print(c.canonical(report).decode())
        return 0 if report["campaign_outcome"] == "complete" else 2
    except (ValueError, OSError, TypeError, KeyError, RecursionError, OverflowError):
        print("Invalid or unpinned collection; qualification HOLD", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
